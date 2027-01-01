//! One Penflow session: handshake, video, input.
//!
//! 1. `transport.accept()`, then [`Outbound`] takes the write half: from
//!    here on every message to the tablet goes through that one task,
//!    control before video, each write with a deadline.
//! 2. `MSG_HELLO_ANDROID` (with a timeout).
//! 3. If a virtual display is configured, enable it once on a blocking
//!    thread, wait for its CCD target, and apply the initial
//!    [`SessionTopology`] (`Extend`, `Duplicate`, or `PenOnly`).
//! 4. Run a unified live-topology phase loop with a single [`InputWorker`]
//!    and `read_loop`:
//!    - `Extend` / `Duplicate`: resolve a fresh capture monitor, start the
//!      engine (applying `max_encode_size` in `Duplicate`), wait for the
//!      first keyframe, send `HELLO_PC` / `CLIENT_CONFIG` / `VIDEO_CONFIG`
//!      and that frame, then run the frame and telemetry pumps.
//!    - `PenOnly`: skip capture/encode and send `HELLO_PC` +
//!      `CLIENT_CONFIG` (`SCREEN_OFF`) while mapping pen input to the
//!      target physical display.
//!    - Live switches from `topology_watch` or external Windows CCD changes
//!      (`Win+P` / Display Settings) transition phases without dropping the
//!      socket, input worker, or VDD PnP device.
//! 5. Every way out sends `PC_GOODBYE`, stops the engine, shuts down the
//!    input worker, and disables the virtual display once.

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::time::{Duration, Instant};

use thiserror::Error;
use tokio::io::AsyncRead;

use penflow_core::encoder::{Codec, EncodedPacket};
use penflow_core::inject::coords::AffineTransform;
use penflow_core::inject::model::PenBackendKind;
use penflow_core::inject::win_ink::InputInjector;
use penflow_core::inject::{PenSample, TouchPoint, TouchState};
use penflow_core::monitors::MonitorInfo;
use penflow_core::Engine;
use penflow_protocol::{
    extract_h264_nals, extract_hevc_nals, read_frame, ClientConfig, HelloAndroid, HelloPc,
    PenEvent, Telemetry, TimeSyncReq, TouchEvent, VideoFrame, CLIENT_CFG_FLAG_HUD,
    CLIENT_CFG_FLAG_SCREEN_OFF, CLIENT_PROTOCOL_REAL_LEAVE, CLIENT_PROTOCOL_STREAM_RESTART,
    CLIENT_PROTOCOL_VIDEO_CROP, CODEC_CAPS_H264, CODEC_CAPS_HEVC, CODEC_H264, CODEC_HEVC,
    FRAME_FLAG_EXTENDED, FRAME_FLAG_KEYFRAME, MSG_ANDROID_GOODBYE, MSG_CLIENT_CONFIG,
    MSG_HELLO_ANDROID, MSG_HELLO_PC, MSG_PEN_EVENT, MSG_REQUEST_IDR, MSG_TELEMETRY,
    MSG_TIME_SYNC_REQ, MSG_TOUCH_EVENT, MSG_VIDEO_CONFIG, MSG_VIDEO_FRAME,
};
use penflow_transport::{Transport, TransportStream};

#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::leave_filter::LeaveFilter;
use crate::outbound::Outbound;
use crate::trace::{TraceHeader, TraceWriter};

use crate::vdd::{
    apply_vdd_topology, force_monitor_mode_checked, query_monitor_mode, query_vdd_topology,
    snapshot_attached_monitor_keys, vdd_topology_matches_desired, wait_for_vdd_target_available,
    wait_for_virtual_monitor, DesiredVddTopology, VddController, VddError, VddTopology,
};

/// Client supports live `MSG_CLIENT_CONFIG` `SCREEN_OFF` transitions mid-session
/// (entering and leaving `PenOnly` without reconnecting).
pub const CLIENT_PROTOCOL_LIVE_SCREEN_OFF: u8 = 3;

/// Aspect-fit GPU downscale cap applied in `SessionTopology::Duplicate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuplicateEncodeCap {
    /// Explicit `(max_width, max_height)` cap (preset, custom, or Match Extend).
    Fixed(u32, u32),
    /// Track the connected Android tablet's native display resolution from `HELLO_ANDROID`.
    Native,
}

/// Active display topology mode for a live session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionTopology {
    /// Virtual display extended as an independent desktop.
    #[default]
    Extend,
    /// Physical display mirrored (cloned via VDD when installed, or captured directly).
    Duplicate,
    /// Input-only pen tablet mode (`SCREEN_OFF` flag; VDD path deactivated in CCD).
    PenOnly,
}

impl SessionTopology {
    /// Map to the desired Windows CCD virtual display topology.
    pub fn to_vdd(self) -> DesiredVddTopology {
        match self {
            Self::Extend => DesiredVddTopology::Extend,
            Self::Duplicate => DesiredVddTopology::Duplicate,
            Self::PenOnly => DesiredVddTopology::PenOnly,
        }
    }

    /// Map an observed Windows CCD VDD topology back into a `SessionTopology`.
    pub fn from_vdd(t: &VddTopology) -> Self {
        match t {
            VddTopology::Extended { .. } => Self::Extend,
            VddTopology::Cloned { .. } => Self::Duplicate,
            VddTopology::Disconnected => Self::PenOnly,
        }
    }
}

/// Session-level errors. Most fan-in from the engine, transport, or protocol;
/// the variants below capture the few cases where the orchestrator wants to
/// surface a more specific message.
#[derive(Debug, Error)]
pub enum SessionError {
    /// Engine startup or runtime failed.
    #[error("engine error: {0}")]
    Engine(#[from] penflow_core::EngineError),

    /// Underlying transport / protocol I/O failed.
    #[error("protocol error: {0}")]
    Protocol(#[from] penflow_protocol::ProtocolError),

    /// The transport could not accept a connection; the caller should
    /// open it again.
    #[error("accepting a connection: {0}")]
    Accept(#[source] std::io::Error),

    /// The tablet connected but sent no `MSG_HELLO_ANDROID` in time.
    #[error("no HELLO from the tablet within {0:?}")]
    HelloTimeout(Duration),

    /// Nothing arrived from the tablet for this long (it pings every
    /// second): the connection is dead.
    #[error("nothing from the tablet for {0:?}")]
    ReadIdle(Duration),

    /// A write to the tablet did not finish in time: it stopped reading.
    #[error("the tablet stopped reading (a write took over {0:?})")]
    WriteTimeout(Duration),

    /// Catch-all for transport-level I/O.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The Android client sent a message we weren't expecting at handshake.
    #[error("expected MSG_HELLO_ANDROID, got 0x{0:02x}")]
    UnexpectedHandshakeMessage(u8),

    /// Waited for the engine's first keyframe but never received one.
    #[error("engine produced no keyframe within {0:?}")]
    NoKeyframe(Duration),

    /// VDD lifecycle (enable / disable / wait-for-DXGI) failed.
    #[error("VDD lifecycle: {0}")]
    Vdd(#[from] VddError),

    /// Starting capture + encode failed. `detail` is the configuration
    /// that was attempted, so a bug report shows what failed and with what.
    #[error("could not start video [{detail}]: {source}")]
    EngineStart {
        /// Resolution, rate, codec, monitor and adapter attempted.
        detail: String,
        /// The engine error (names the failing API where known).
        #[source]
        source: penflow_core::EngineError,
    },

    /// The capture/encode thread stopped mid-session; the video is gone.
    #[error("video capture/encode stopped: {0}")]
    EngineStopped(String),

    /// The Android client reported a fatal error (e.g. hardware MediaCodec rejected
    /// the stream resolution/FPS/codec) before disconnecting.
    #[error("tablet error: {0}")]
    ClientFatal(String),
}

/// What [`Session::run`] sends to its caller through the event channel.
#[derive(Clone, Debug)]
pub enum SessionEvent {
    /// Transport connection was accepted; handshake about to start.
    Connecting {
        /// Human-readable peer identifier (e.g. `adb:127.0.0.1:1234`).
        peer: String,
    },
    /// Handshake completed; streaming is live.
    Connected {
        /// Human-readable peer identifier.
        peer: String,
        /// Android-side display width reported in `HELLO_ANDROID`.
        device_width: u16,
        /// Android-side display height reported in `HELLO_ANDROID`.
        device_height: u16,
        /// Where pen input goes: VMulti, or the synthetic pen without it.
        pen_backend: PenBackendKind,
    },
    /// Clean disconnect from the client (`MSG_ANDROID_GOODBYE` or EOF).
    Disconnected,
    /// Recoverable error — the read or write loop ended unexpectedly. The
    /// caller can re-run the session.
    Errored(String),
    /// Windows externally changed the VDD display topology (e.g. via Win+P or
    /// Display Settings). Never emitted for Penflow-initiated switches.
    TopologyChanged(SessionTopology),
    /// The tablet socket closed abruptly (EOF/reset without `MSG_ANDROID_GOODBYE`)
    /// while streaming video. Used by `service.rs` to catch silent decoder crash loops.
    ClientDroppedAbruptly {
        /// Elapsed duration since the active video stream sent its first keyframe.
        stream_age: Duration,
        /// Human-readable `<w>x<h>@<fps> <codec>` description of the active stream.
        stream_summary: String,
    },
}

/// Configuration for one session.
#[derive(Debug)]
pub struct SessionConfig {
    /// Monitor to capture when not using VDD. When `vdd` is `Some`, the
    /// session enables the virtual driver after the Android handshake and
    /// captures the resulting virtual monitor instead — this field is the
    /// fallback for `vdd: None`.
    pub monitor: MonitorInfo,
    /// Encoder codec.
    pub codec: Codec,
    /// Encoder bitrate.
    pub bitrate_bps: u32,
    /// Encoder frame rate.
    pub fps: u32,
    /// Optional periodic IDR cadence. This is a transport/decoder recovery
    /// guard: if the Android hardware decoder corrupts one reference frame,
    /// the next IDR bounds how long the corruption can propagate.
    pub idr_interval: Option<Duration>,
    /// Optional motion-recovery trigger. When a non-IDR packet exceeds this
    /// many coded bytes, request an IDR for the next frame. Useful for USB AOA
    /// on Qualcomm where corruption is triggered by large motion P-frames.
    pub motion_idr_threshold_bytes: Option<usize>,
    /// Minimum interval between motion-triggered IDR requests.
    pub motion_idr_min_interval: Duration,
    /// Optional Virtual Display Driver controller. When set, the session
    /// calls `enable()` once after `HELLO_ANDROID`, applies the active
    /// [`SessionTopology`] via Windows CCD (`Extend`, `Duplicate`, or
    /// `PenOnly`), and keeps the PnP device enabled across live mode
    /// switches so `Win+P` / Display Settings stay synced. On disconnect
    /// (or panic / Drop), `disable()` removes the virtual monitor from the
    /// idle desktop.
    pub vdd: Option<VddController>,
    /// Desired `(width, height)` for the VDD monitor. After Windows attaches
    /// the virtual output in `SessionTopology::Extend`, the session verifies
    /// `VddTopology::Extended` in CCD, compares the actual mode DXGI reports
    /// against this target (trimmed for `top_inset_px`), and — if they
    /// disagree — calls `force_monitor_mode` to override the saved extend
    /// mode. Required because `vdd_settings.xml` controls what the driver
    /// publishes via EDID, while Windows replays the *last saved* extend
    /// resolution under `SDC_VIRTUAL_MODE_AWARE`. Never invoked on cloned
    /// physical monitors. `None` skips the override.
    pub vdd_target_resolution: Option<(u32, u32)>,
    /// Optional callback that writes `vdd_settings.xml` (resolved `(width, height)`
    /// and configured GPU `friendlyname`) after any stale-enabled VDD is disabled
    /// and right before the VDD PnP device is enabled.
    pub vdd_prepare_settings: Option<VddSettingsWriter>,
    /// Whether the Android HUD overlay should be enabled. Forwarded to
    /// the client via `MSG_CLIENT_CONFIG` immediately after the handshake.
    pub hud_enabled: bool,
    /// Initial display topology for the session (`Extend`, `Duplicate`, or `PenOnly`).
    pub topology: SessionTopology,
    /// Optional aspect-fit GPU downscale cap applied only in
    /// `SessionTopology::Duplicate`.
    pub max_encode_size: Option<DuplicateEncodeCap>,
    /// Optional target physical monitor GDI device name (e.g. `\\.\DISPLAY1`) for
    /// `Duplicate` and `PenOnly` modes. `None` picks the primary display.
    pub target_monitor_device: Option<String>,
    /// Optional live topology channel (GUI -> Session) for mid-session mode switches.
    pub topology_watch: Option<tokio::sync::watch::Receiver<SessionTopology>>,
    /// Drop inbound `MSG_TOUCH_EVENT` frames before they reach the
    /// injector. Pen samples are unaffected.
    pub disable_touch: bool,
    /// Optional live-update stream for `disable_touch`. Applied immediately
    /// without tearing down the session; toggling on releases any currently
    /// pressed touch contacts.
    pub disable_touch_watch: Option<tokio::sync::watch::Receiver<bool>>,
    /// Pen-button bindings to apply on the per-session injector. Default
    /// is the engine's `PenButtonProfile::default()` (Ctrl/Shift/E). The
    /// GUI converts user-edited `settings::PenBindings` to this struct
    /// in `service.rs::build_session_config` so the saved bindings
    /// actually reach the synthetic-pointer layer (issue #6).
    pub pen_profile: penflow_core::inject::binding::PenButtonProfile,
    /// Optional live-update stream for `pen_profile` (pen-button bindings
    /// and tilt sensitivity). When `Some`, `read_loop` applies updates
    /// immediately without tearing down the session.
    pub pen_profile_watch:
        Option<tokio::sync::watch::Receiver<penflow_core::inject::binding::PenButtonProfile>>,
    /// Pen pressure response curve + input/output deadzones.
    pub pressure_curve: penflow_core::inject::pressure::PressureCurve,
    /// Optional live-update stream for `pressure_curve`. When `Some`,
    /// `read_loop` applies updates immediately without tearing down the session.
    pub pressure_curve_watch:
        Option<tokio::sync::watch::Receiver<penflow_core::inject::pressure::PressureCurve>>,
    /// Builds the per-session input injector. `None` = the production
    /// Win32 injector. Tests and headless runs pass a factory that wraps a
    /// `RecordingSink`, so a whole session can run without touching the
    /// live desktop.
    pub injector_factory: Option<InjectorFactory>,
    /// Record every inbound client frame to this JSON-lines file (see
    /// [`crate::trace`]). The GUI fills it from `PENFLOW_INPUT_TRACE`.
    pub input_trace: Option<PathBuf>,
}

/// Factory for the per-session [`InputInjector`].
#[derive(Clone)]
pub struct InjectorFactory(
    /// The constructor.
    pub Arc<dyn Fn() -> penflow_core::EngineResult<InputInjector> + Send + Sync>,
);

impl std::fmt::Debug for InjectorFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InjectorFactory(..)")
    }
}

/// Writes `vdd_settings.xml` (resolved `(width, height)` and GPU `friendlyname`)
/// after any stale VDD is disabled and before enabling the VDD.
#[derive(Clone)]
pub struct VddSettingsWriter(
    /// The writer callback.
    pub Arc<dyn Fn(u32, u32) -> Result<(), String> + Send + Sync>,
);

impl std::fmt::Debug for VddSettingsWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VddSettingsWriter(..)")
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            // Caller MUST overwrite `monitor` — there's no sensible default.
            monitor: MonitorInfo {
                adapter_index: 0,
                adapter_luid: 0,
                adapter_name: String::new(),
                adapter_vendor_id: 0,
                adapter_device_id: 0,
                adapter_is_software: false,
                output_index_within_adapter: 0,
                device_name: String::new(),
                width: 0,
                height: 0,
                desktop_coords: (0, 0, 0, 0),
                rotation: 1,
                attached_to_desktop: false,
                looks_virtual: false,
            },
            // HEVC default. Earlier research suggested H.264 because
            // moonlight-android #1471 documents HEVC issues on Snapdragon
            // 8s Gen 3 — but the actual fix was selecting the
            // `.low_latency` decoder variant explicitly (which works
            // for BOTH avc and hevc on this silicon, contrary to the
            // initial assumption that only AVC had one). HEVC +
            // c2.qti.hevc.decoder.low_latency measured ~7-9 ms steady
            // on the dev rig; H.264 + ConstrainedBaseline +
            // c2.qti.avc.decoder.low_latency measured ~15 ms steady
            // because NVENC's H.264 SPS still inflates max_num_ref_frames
            // and Adreno's AVC LL path honours that, expanding the DPB.
            // HEVC's low-latency component handles its own SPS more
            // cleanly. H.264 is kept as `Codec::H264` for clients that
            // need it (e.g. older devices without HEVC decode).
            codec: Codec::Hevc,
            bitrate_bps: 50_000_000,
            // 120 fps to match the MovinkPad Pro 14's 120 Hz panel and the
            // VDD config's 120 Hz mode (tools/vdd/vdd_settings.xml). Going
            // 60 here means the panel renders the same frame twice and
            // perceived smoothness drops by half. NVENC HEVC P1 ULL on
            // RTX 5070 handles 120 fps × 2880×1800 well within budget
            // (~3 ms encode at 60, scales sub-linearly).
            fps: 120,
            idr_interval: None,
            motion_idr_threshold_bytes: None,
            motion_idr_min_interval: Duration::from_millis(250),
            vdd: None,
            vdd_target_resolution: None,
            vdd_prepare_settings: None,
            hud_enabled: true,
            topology: SessionTopology::Extend,
            max_encode_size: None,
            target_monitor_device: None,
            topology_watch: None,
            disable_touch: false,
            disable_touch_watch: None,
            pen_profile: penflow_core::inject::binding::PenButtonProfile::default(),
            pen_profile_watch: None,
            pressure_curve: penflow_core::inject::pressure::PressureCurve::default(),
            pressure_curve_watch: None,
            injector_factory: None,
            input_trace: None,
        }
    }
}

/// Runtime counters; the telemetry pump samples this each tick. `dropped`
/// deltas are tracked per-stream in `telemetry_pump` from `queue.stats()`
/// plus `frames_skipped`.
///
/// The encode-cost ring is bounded at `ENCODE_RING_CAPACITY` samples so
/// per-second p99 is computed over a stable window regardless of frame rate.
/// `StdMutex` (not `tokio::sync::Mutex`) because the writer is a sync call
/// from the blocking-style `frame_pump` and contention is one-per-frame.
#[derive(Default)]
struct Stats {
    frames: AtomicU32,
    /// Frames `frame_pump` skipped while waiting for a keyframe after the
    /// queue dropped frames. Swapped each telemetry tick.
    frames_skipped: AtomicU32,
    encode_us_ring: StdMutex<VecDeque<u32>>,
}

const ENCODE_RING_CAPACITY: usize = 256;

/// How long the tablet has to send `HELLO_ANDROID` after connecting.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

/// A session that hears nothing from the tablet this long is dead. The
/// tablet sends a time-sync request every second.
const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Engine restarts allowed within [`RESTART_WINDOW`]; one more ends the
/// session.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(60);

/// Recent engine restarts, to stop a restart loop.
#[derive(Default)]
struct Restarts(VecDeque<Instant>);

impl Restarts {
    /// Record a restart if the budget allows one.
    fn allow(&mut self) -> bool {
        let now = Instant::now();
        while self
            .0
            .front()
            .is_some_and(|t| now.duration_since(*t) > RESTART_WINDOW)
        {
            self.0.pop_front();
        }
        if self.0.len() >= MAX_RESTARTS {
            return false;
        }
        self.0.push_back(now);
        true
    }

    /// Clear the restart history (used after topology transitions).
    fn reset(&mut self) {
        self.0.clear();
    }
}

/// How long the end of a session waits for the goodbye to be written.
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(3);

/// How often `frame_pump` repeats its IDR request while it waits for a
/// keyframe after dropped frames.
const RESYNC_IDR_RETRY: Duration = Duration::from_millis(500);

impl Stats {
    fn record_encode_us(&self, us: u32) {
        let mut ring = self.encode_us_ring.lock().expect("encode ring poisoned");
        if ring.len() == ENCODE_RING_CAPACITY {
            ring.pop_front();
        }
        ring.push_back(us);
    }

    /// `(avg, p99)` over the current ring contents. `(0, 0)` if empty.
    fn encode_us_summary(&self) -> (u32, u32) {
        let ring = self.encode_us_ring.lock().expect("encode ring poisoned");
        if ring.is_empty() {
            return (0, 0);
        }
        let sum: u64 = ring.iter().map(|v| *v as u64).sum();
        let avg = (sum / ring.len() as u64) as u32;
        let mut sorted: Vec<u32> = ring.iter().copied().collect();
        sorted.sort_unstable();
        let idx = ((sorted.len() - 1) as f64 * 0.99) as usize;
        (avg, sorted[idx])
    }
}

/// One Penflow session. `run()` blocks for the lifetime of the connection.
pub struct Session {
    cfg: SessionConfig,
}

impl Session {
    /// Create the session orchestrator. Doesn't open the transport yet —
    /// that happens in [`Self::run`].
    pub fn new(cfg: SessionConfig) -> Self {
        Self { cfg }
    }

    fn make_injector(&self) -> Result<InputInjector, SessionError> {
        Ok(match &self.cfg.injector_factory {
            Some(f) => (f.0)()?,
            None => InputInjector::new()?,
        })
    }

    /// Open the input trace if one was requested. Failure only logs.
    fn open_trace(
        &self,
        android: &HelloAndroid,
        target: (i32, i32, u32, u32, u32),
        vscreen: (i32, i32, u32, u32),
    ) -> Option<TraceWriter> {
        let path = self.cfg.input_trace.as_ref()?;
        let header = TraceHeader {
            tablet: (android.display_width, android.display_height),
            target,
            vscreen,
            client_protocol: Some(android.protocol_version),
        };
        match TraceWriter::create(path, header) {
            Ok(w) => {
                eprintln!("[session] recording input trace to {}", path.display());
                Some(w)
            }
            Err(e) => {
                eprintln!(
                    "[session] cannot create input trace {}: {e}",
                    path.display()
                );
                None
            }
        }
    }

    /// Run one session: accept a connection, do the handshake, stream video
    /// and dispatch input until the client disconnects.
    ///
    /// `events` (optional) receives lifecycle notifications.
    ///
    /// `finish` (optional): when the caller sends on (or drops) the matching
    /// `Sender`, the session wraps up at whatever stage it is in (waiting
    /// for a connection, starting the virtual display or the engine, or
    /// streaming) and says goodbye to the tablet. `None` runs until the
    /// tablet disconnects.
    pub async fn run(
        self,
        transport: Arc<dyn Transport>,
        events: Option<tokio::sync::mpsc::Sender<SessionEvent>>,
        finish: Option<tokio::sync::oneshot::Receiver<()>>,
    ) -> Result<(), SessionError> {
        let session_start = Instant::now();
        let mut finish = Finish::new(finish);

        // Accept FIRST: the engine starts after the handshake, so the
        // encoder's first keyframe isn't evicted while we wait for Android.
        let stream = match finish.unless(transport.accept()).await {
            None => return Ok(()),
            Some(r) => r.map_err(SessionError::Accept)?,
        };
        let TransportStream {
            reader,
            writer,
            peer_label,
        } = stream;
        notify(
            &events,
            SessionEvent::Connecting {
                peer: peer_label.clone(),
            },
        )
        .await;

        let (out, writer_task) = Outbound::spawn(writer, session_start);
        let link = Link {
            out,
            peer: peer_label,
            events,
            session_start,
        };
        let result = self.serve(&link, reader, &mut finish).await;

        // Every way out says goodbye: over `adb reverse` the tablet doesn't
        // see the PC close the socket, and would sit on a dead connection.
        let Link { out, events, .. } = link;
        out.goodbye();
        drop(out);
        let mut writer_task = writer_task;
        if tokio::time::timeout(GOODBYE_TIMEOUT, &mut writer_task)
            .await
            .is_err()
        {
            writer_task.abort();
        }

        notify(
            &events,
            match &result {
                Ok(()) => SessionEvent::Disconnected,
                Err(e) => SessionEvent::Errored(format!("{e}")),
            },
        )
        .await;
        result
    }

    /// Everything after the connection is accepted: `HELLO_ANDROID`, then
    /// the unified live-topology session loop.
    async fn serve(
        self,
        link: &Link,
        mut reader: Box<dyn AsyncRead + Send + Unpin>,
        finish: &mut Finish,
    ) -> Result<(), SessionError> {
        let hello = tokio::time::timeout(HELLO_TIMEOUT, read_frame(&mut reader));
        let (msg_id, payload) = match finish.unless(hello).await {
            None => return Ok(()),
            Some(Err(_)) => return Err(SessionError::HelloTimeout(HELLO_TIMEOUT)),
            Some(Ok(Err(penflow_protocol::ProtocolError::Io(e))))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                eprintln!("[session] {} closed before HELLO_ANDROID", link.peer);
                return Ok(());
            }
            Some(Ok(r)) => r?,
        };
        if msg_id != MSG_HELLO_ANDROID {
            return Err(SessionError::UnexpectedHandshakeMessage(msg_id));
        }
        let android = HelloAndroid::decode(&payload)?;
        let initial_topology =
            peek_initial_watch_value(self.cfg.topology_watch.as_ref(), self.cfg.topology);
        eprintln!(
            "[session] HELLO_ANDROID from {}: {}x{} (top_inset={}px) pen_max_pressure={} caps=0b{:08b} protocol={} topology={:?}",
            link.peer,
            android.display_width,
            android.display_height,
            android.top_inset_px,
            android.pen_max_pressure,
            android.codec_caps,
            android.protocol_version,
            initial_topology,
        );

        self.serve_session(link, reader, finish, android).await
    }

    /// Unified session lifecycle across `Extend`, `Duplicate`, and `PenOnly`.
    /// The virtual display (if any) stays enabled across live mode switches
    /// and is released once on a blocking thread when the session exits.
    async fn serve_session(
        mut self,
        link: &Link,
        reader: Box<dyn AsyncRead + Send + Unpin>,
        finish: &mut Finish,
        android: HelloAndroid,
    ) -> Result<(), SessionError> {
        let mut vdd = self.cfg.vdd.take();
        let mut vdd_in_flight: Option<tokio::task::JoinHandle<VddController>> = None;
        let vdd_cancel = Arc::new(AtomicBool::new(false));
        let result = self
            .run_session_loop(
                link,
                reader,
                finish,
                android,
                &mut vdd,
                &mut vdd_in_flight,
                &vdd_cancel,
            )
            .await;
        if let Some(handle) = vdd_in_flight.take() {
            vdd_cancel.store(true, Ordering::Release);
            if let Ok(v) = handle.await {
                let _ = tokio::task::spawn_blocking(move || drop(v)).await;
            }
        }
        if let Some(v) = vdd {
            let _ = tokio::task::spawn_blocking(move || drop(v)).await;
        }
        result
    }

    /// Enable the virtual display once after `HELLO_ANDROID`, wait for its
    /// CCD target to publish, and apply the initial Windows CCD topology.
    #[allow(clippy::too_many_arguments)]
    async fn enable_vdd_once(
        &self,
        vdd: &mut Option<VddController>,
        vdd_in_flight: &mut Option<tokio::task::JoinHandle<VddController>>,
        vdd_cancel: &Arc<AtomicBool>,
        vdd_target_res: Option<(u32, u32)>,
        current_topology: &mut SessionTopology,
        topology_watch: &mut Option<tokio::sync::watch::Receiver<SessionTopology>>,
        expected_topology: &Arc<StdMutex<SessionTopology>>,
        ignore_ccd_until: &Arc<StdMutex<Instant>>,
        ccd_epoch: &Arc<AtomicU64>,
    ) -> Result<(String, Vec<String>), SessionError> {
        let mut v = vdd.take().expect("enable_vdd_once without a VDD");
        eprintln!(
            "[session] enabling VDD device '{}' ({})",
            v.friendly_name(),
            v.instance_id()
        );
        let instance_id = v.instance_id().to_string();
        let prepare = self.cfg.vdd_prepare_settings.clone();
        let cancel = vdd_cancel.clone();
        let (res_tx, res_rx) = tokio::sync::oneshot::channel();
        let handle = tokio::task::spawn_blocking(move || {
            if let Some(result) = prepare_and_enable_vdd(
                &mut v,
                &cancel,
                prepare,
                vdd_target_res,
                snapshot_attached_monitor_keys,
            ) {
                let _ = res_tx.send(result);
            }
            v
        });
        *vdd_in_flight = Some(handle);
        let enabled = res_rx.await.map_err(|_| {
            SessionError::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "VDD enable task terminated before reporting a result",
            ))
        })?;
        // Keep the JoinHandle in `vdd_in_flight` across `.await` so `finish`
        // cancellation still hands ownership back to `serve_session` cleanup.
        let join_res = vdd_in_flight
            .as_mut()
            .expect("VDD enable handle missing")
            .await;
        *vdd_in_flight = None;
        let v = join_res.map_err(|e| std::io::Error::other(format!("VDD enable: {e}")))?;
        *vdd = Some(v);
        let baseline_attached = enabled?;

        let published = wait_for_vdd_target_available(Duration::from_secs(10)).await?;

        // Pick up any GUI topology change made while the VDD PnP device was
        // enabling or waiting for CCD publication.
        if let Some(rx) = topology_watch.as_mut() {
            if rx.has_changed().unwrap_or(false) {
                let updated = *rx.borrow_and_update();
                if updated != *current_topology {
                    eprintln!(
                        "[session] topology changed in GUI while enabling VDD: {:?} -> {:?}",
                        *current_topology, updated
                    );
                    *current_topology = updated;
                }
            }
        }
        let target_topology = *current_topology;
        *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) = target_topology;

        // Only mutate Windows CCD on startup if the observed VDD topology does
        // not already match the desired mode and target physical display.
        if vdd_topology_matches_desired(
            &published,
            target_topology.to_vdd(),
            self.cfg.target_monitor_device.as_deref(),
        ) {
            eprintln!(
                "[session] VDD target published in CCD ({published:?}) already matches {target_topology:?}; skipping startup apply_vdd_topology"
            );
            return Ok((instance_id, baseline_attached));
        }
        eprintln!(
            "[session] VDD target published in CCD ({published:?}); applying {target_topology:?}"
        );

        ccd_epoch.fetch_add(1, Ordering::AcqRel);
        *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner()) =
            Instant::now() + Duration::from_millis(750);
        let target_dev = self.cfg.target_monitor_device.clone();
        let applied = tokio::task::spawn_blocking(move || {
            apply_vdd_topology(target_topology.to_vdd(), target_dev.as_deref())
        })
        .await
        .map_err(|e| std::io::Error::other(format!("apply_vdd_topology join: {e}")))?;
        ccd_epoch.fetch_add(1, Ordering::AcqRel);
        *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner()) =
            Instant::now() + Duration::from_millis(750);
        if let Err(e) = applied {
            if target_topology == SessionTopology::Extend {
                return Err(e.into());
            }
            eprintln!(
                "[session] initial apply_vdd_topology({target_topology:?}) failed: {e} (continuing with physical display)"
            );
            // Keep expected_topology aligned with actual CCD state so the
            // background poller does not snap the session back after 750 ms.
            if let Ok(Ok(Some(actual))) = tokio::task::spawn_blocking(query_vdd_topology).await {
                *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) =
                    SessionTopology::from_vdd(&actual);
            }
        }
        Ok((instance_id, baseline_attached))
    }

    /// Re-enumerate DXGI displays and pick the target physical monitor for
    /// `Duplicate` / `PenOnly` (or VDD-less `Extend` fallback).
    async fn resolve_physical_monitor(&self, preferred_device: Option<&str>) -> MonitorInfo {
        let fallback = self.cfg.monitor.clone();
        let target = preferred_device
            .map(str::to_string)
            .or_else(|| self.cfg.target_monitor_device.clone())
            .filter(|s| !s.trim().is_empty());
        if target.is_none() && is_synthetic_monitor(&fallback) {
            return fallback;
        }
        match tokio::task::spawn_blocking(Engine::list_monitors).await {
            Ok(Ok(mons)) => pick_target_physical_monitor(&mons, target.as_deref(), &fallback),
            Ok(Err(e)) => {
                eprintln!(
                    "[session] re-enumerate monitors failed: {e:?}; using cached monitor info"
                );
                fallback
            }
            Err(e) => {
                eprintln!(
                    "[session] re-enumerate monitors join failed: {e}; using cached monitor info"
                );
                fallback
            }
        }
    }

    /// Resolve a fresh [`MonitorInfo`] for a video phase (`Extend` or `Duplicate`).
    ///
    /// In `Extend` with VDD, verifies `VddTopology::Extended` before ever
    /// calling [`force_monitor_mode`] so a cloned physical display is never
    /// touched by `ChangeDisplaySettingsEx`.
    #[allow(clippy::too_many_arguments)]
    async fn resolve_video_monitor(
        &self,
        topology: SessionTopology,
        has_vdd: bool,
        vdd_instance_id: Option<&str>,
        baseline_attached: Option<&[String]>,
        vdd_target_res: Option<(u32, u32)>,
        ignore_ccd_until: &Arc<StdMutex<Instant>>,
        ccd_epoch: &Arc<AtomicU64>,
    ) -> Result<MonitorInfo, SessionError> {
        match topology {
            SessionTopology::Extend => {
                if !has_vdd {
                    if self.cfg.target_monitor_device.is_none()
                        && !self.cfg.monitor.device_name.is_empty()
                        && !is_synthetic_monitor(&self.cfg.monitor)
                    {
                        let want_luid = self.cfg.monitor.adapter_luid;
                        let want_dev = self.cfg.monitor.device_name.clone();
                        if let Ok(Ok(mons)) =
                            tokio::task::spawn_blocking(Engine::list_monitors).await
                        {
                            if let Some(m) = mons.into_iter().find(|m| {
                                m.attached_to_desktop
                                    && !m.adapter_is_software
                                    && m.adapter_luid == want_luid
                                    && m.device_name.eq_ignore_ascii_case(&want_dev)
                            }) {
                                return Ok(m);
                            }
                        }
                        return Ok(self.cfg.monitor.clone());
                    }
                    return Ok(self.resolve_physical_monitor(None).await);
                }
                let mut virt = wait_for_virtual_monitor(
                    Duration::from_secs(15),
                    vdd_instance_id,
                    baseline_attached,
                )
                .await?;
                let dev_for_mode = virt.device_name.clone();
                let actual_hz = tokio::task::spawn_blocking(move || {
                    query_monitor_mode(&dev_for_mode).map(|(_, _, hz)| hz)
                })
                .await
                .ok()
                .flatten();
                eprintln!(
                    "[session] virtual monitor up: {} {}x{}@{}Hz on {} (adapter LUID 0x{:016x})",
                    virt.device_name,
                    virt.width,
                    virt.height,
                    actual_hz.unwrap_or(0),
                    virt.adapter_name,
                    virt.adapter_luid
                );

                let (target_w, target_h) = vdd_target_res.unwrap_or((virt.width, virt.height));
                let target_hz = self.cfg.fps;
                let res_mismatch =
                    vdd_target_res.is_some_and(|(w, h)| virt.width != w || virt.height != h);
                let hz_mismatch = target_hz > 0 && actual_hz != Some(target_hz);

                if res_mismatch || hz_mismatch {
                    let confirmed_extended = matches!(
                        tokio::task::spawn_blocking(query_vdd_topology).await,
                        Ok(Ok(Some(VddTopology::Extended { gdi_device_name })))
                            if gdi_device_name.eq_ignore_ascii_case(&virt.device_name)
                    );
                    if !confirmed_extended {
                        eprintln!(
                            "[session] skipping force_monitor_mode on {} — CCD does not report it as Extended VDD",
                            virt.device_name
                        );
                    } else {
                        eprintln!(
                            "[session] VDD mode mismatch — actual {}x{}@{}Hz, target {}x{}@{}Hz; forcing via ChangeDisplaySettingsEx",
                            virt.width,
                            virt.height,
                            actual_hz.unwrap_or(0),
                            target_w,
                            target_h,
                            target_hz
                        );
                        ccd_epoch.fetch_add(1, Ordering::AcqRel);
                        *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner()) =
                            Instant::now() + Duration::from_millis(750);
                        let dev_name = virt.device_name.clone();
                        let forced = tokio::task::spawn_blocking(move || {
                            force_monitor_mode_checked(&dev_name, target_w, target_h, target_hz)
                        })
                        .await;
                        ccd_epoch.fetch_add(1, Ordering::AcqRel);
                        *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner()) =
                            Instant::now() + Duration::from_millis(750);
                        match forced {
                            Ok(Err(e)) => {
                                eprintln!(
                                    "[session] force_monitor_mode failed: {e} — continuing at {}x{}@{}Hz",
                                    virt.width,
                                    virt.height,
                                    actual_hz.unwrap_or(0)
                                );
                            }
                            Err(e) => {
                                eprintln!(
                                    "[session] force_monitor_mode join failed: {e} — continuing at {}x{}@{}Hz",
                                    virt.width,
                                    virt.height,
                                    actual_hz.unwrap_or(0)
                                );
                            }
                            Ok(Ok(outcome)) => {
                                let want_hz = outcome.applied_refresh_hz;
                                let deadline = Instant::now() + Duration::from_secs(3);
                                loop {
                                    match wait_for_virtual_monitor(
                                        Duration::from_secs(1),
                                        vdd_instance_id,
                                        baseline_attached,
                                    )
                                    .await
                                    {
                                        Ok(refreshed) => {
                                            let dev_poll = refreshed.device_name.clone();
                                            let polled_hz =
                                                tokio::task::spawn_blocking(move || {
                                                    query_monitor_mode(&dev_poll)
                                                        .map(|(_, _, hz)| hz)
                                                })
                                                .await
                                                .ok()
                                                .flatten();
                                            let dims_ok = refreshed.width == target_w
                                                && refreshed.height == target_h;
                                            let hz_ok = want_hz.is_none() || polled_hz == want_hz;
                                            if dims_ok && hz_ok {
                                                eprintln!(
                                                    "[session] VDD mode forced: {} {}x{}@{}Hz",
                                                    refreshed.device_name,
                                                    refreshed.width,
                                                    refreshed.height,
                                                    polled_hz.unwrap_or(0)
                                                );
                                                virt = refreshed;
                                                break;
                                            }
                                            if Instant::now() >= deadline {
                                                eprintln!(
                                                    "[session] VDD mode after force_monitor_mode still {}x{}@{}Hz (wanted {}x{}@{}Hz) — proceeding",
                                                    refreshed.width,
                                                    refreshed.height,
                                                    polled_hz.unwrap_or(0),
                                                    target_w,
                                                    target_h,
                                                    want_hz.unwrap_or(0)
                                                );
                                                virt = refreshed;
                                                break;
                                            }
                                            tokio::time::sleep(Duration::from_millis(100)).await;
                                        }
                                        Err(e) => {
                                            eprintln!(
                                                "[session] re-poll after force_monitor_mode failed: {e} — proceeding with stale dims {}x{}",
                                                virt.width, virt.height
                                            );
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // DXGI can take a moment to settle a freshly attached output.
                tokio::time::sleep(Duration::from_millis(500)).await;
                Ok(virt)
            }
            SessionTopology::Duplicate => {
                let cloned_device = if has_vdd {
                    match tokio::task::spawn_blocking(query_vdd_topology).await {
                        Ok(Ok(Some(VddTopology::Cloned {
                            source_gdi_device_name,
                        }))) if !source_gdi_device_name.is_empty() => Some(source_gdi_device_name),
                        _ => None,
                    }
                } else {
                    None
                };
                let preferred = cloned_device
                    .as_deref()
                    .or(self.cfg.target_monitor_device.as_deref());
                Ok(self.resolve_physical_monitor(preferred).await)
            }
            SessionTopology::PenOnly => {
                unreachable!("resolve_video_monitor called for PenOnly")
            }
        }
    }

    /// Start the engine on a blocking thread (trying routes can take
    /// seconds). Packets are stamped against `session_start`, the clock the
    /// time-sync replies use. `None`: the caller asked to finish; the
    /// blocking start then completes on its own and drops the engine.
    async fn start_engine(
        &self,
        link: &Link,
        finish: &mut Finish,
        monitor: &MonitorInfo,
        android: &HelloAndroid,
        max_encode_size: Option<(u32, u32)>,
    ) -> Option<Result<Engine, SessionError>> {
        let codecs = codec_order(self.cfg.codec, android.codec_caps);
        let cap_desc = max_encode_size
            .map(|(w, h)| format!(" (cap {w}x{h})"))
            .unwrap_or_default();
        let detail = format!(
            "{}x{}@{} {:?} {} Mbps{} on {} \"{}\" (adapter \"{}\", vendor 0x{:04X})",
            monitor.width,
            monitor.height,
            self.cfg.fps,
            codecs,
            self.cfg.bitrate_bps / 1_000_000,
            cap_desc,
            monitor.device_name,
            if monitor.looks_virtual {
                "virtual"
            } else {
                "monitor"
            },
            monitor.adapter_name,
            monitor.adapter_vendor_id,
        );
        let supports_crop = android.protocol_version >= CLIENT_PROTOCOL_VIDEO_CROP;
        let builder = Engine::builder(monitor.clone())
            .codecs(codecs)
            .bitrate_bps(self.cfg.bitrate_bps)
            .fps(self.cfg.fps)
            .pts_epoch(link.session_start)
            .max_encode_size(max_encode_size)
            .pad_mod8(supports_crop);
        let joined = finish
            .unless(tokio::task::spawn_blocking(move || builder.start()))
            .await?;
        Some(match joined {
            Err(e) => Err(std::io::Error::other(format!("engine start: {e}")).into()),
            Ok(started) => started.map_err(|source| SessionError::EngineStart { detail, source }),
        })
    }

    /// Run the unified live session loop across `Extend`, `Duplicate`, and
    /// `PenOnly` with a single `InputWorker`, single `read_loop`, and single
    /// VDD lifetime.
    #[allow(clippy::too_many_arguments)]
    async fn run_session_loop(
        &self,
        link: &Link,
        reader: Box<dyn AsyncRead + Send + Unpin>,
        finish: &mut Finish,
        android: HelloAndroid,
        vdd: &mut Option<VddController>,
        vdd_in_flight: &mut Option<tokio::task::JoinHandle<VddController>>,
        vdd_cancel: &Arc<AtomicBool>,
    ) -> Result<(), SessionError> {
        let out = &link.out;
        let mut topology_watch = self.cfg.topology_watch.clone();
        let mut current_topology =
            resolve_initial_watch_value(&mut topology_watch, self.cfg.topology);
        let mut disable_touch_watch = self.cfg.disable_touch_watch.clone();
        let initial_disable_touch =
            resolve_initial_watch_value(&mut disable_touch_watch, self.cfg.disable_touch);
        let mut pressure_curve_watch = self.cfg.pressure_curve_watch.clone();
        let mut pen_profile_watch = self.cfg.pen_profile_watch.clone();
        let client_supports_live_screen_off =
            android.protocol_version >= CLIENT_PROTOCOL_LIVE_SCREEN_OFF;
        let can_restart = android.protocol_version >= CLIENT_PROTOCOL_STREAM_RESTART;
        let supports_crop = android.protocol_version >= CLIENT_PROTOCOL_VIDEO_CROP;

        // Build the injector before VDD/DXGI enumeration and engine startup:
        // it sets PER_MONITOR_AWARE_V2 process-wide (keeping captured and
        // injected coordinates in physical pixels) and keeps HID setup out
        // of the unconsumed-queue window before `wait_for_keyframe`.
        let mut injector = self.make_injector()?;
        injector
            .set_release_bindings_on_leave(android.protocol_version >= CLIENT_PROTOCOL_REAL_LEAVE);
        let initial_profile =
            resolve_initial_watch_value(&mut pen_profile_watch, self.cfg.pen_profile.clone());
        injector.set_pen_profile(initial_profile);
        let initial_curve =
            resolve_initial_watch_value(&mut pressure_curve_watch, self.cfg.pressure_curve);
        injector.set_pressure_curve(initial_curve);

        let vdd_target_res = self.cfg.vdd_target_resolution.map(|(req_w, req_h)| {
            let (adj_w, adj_h) = adjust_resolution_for_top_inset(
                req_w,
                req_h,
                android.display_width,
                android.display_height,
                android.top_inset_px,
                !supports_crop,
            );
            if (adj_w, adj_h) != (req_w, req_h) {
                eprintln!(
                    "[session] adjusted VDD target {req_w}x{req_h} -> {adj_w}x{adj_h} \
                     (tablet {}x{}, top_inset={}px)",
                    android.display_width, android.display_height, android.top_inset_px
                );
            }
            (adj_w, adj_h)
        });

        let has_vdd = vdd.is_some();
        let expected_topology = Arc::new(StdMutex::new(current_topology));
        let ignore_ccd_until = Arc::new(StdMutex::new(Instant::now()));
        let ccd_epoch = Arc::new(AtomicU64::new(0));

        let (vdd_instance_id, baseline_attached) = if has_vdd {
            match finish
                .unless(self.enable_vdd_once(
                    vdd,
                    vdd_in_flight,
                    vdd_cancel,
                    vdd_target_res,
                    &mut current_topology,
                    &mut topology_watch,
                    &expected_topology,
                    &ignore_ccd_until,
                    &ccd_epoch,
                ))
                .await
            {
                None => return Ok(()),
                Some(Ok((inst, base))) => (Some(inst), Some(base)),
                Some(Err(e)) => return Err(e),
            }
        } else {
            (None, None)
        };

        let input_worker = InputWorker::spawn(injector)?;
        let input_tx = input_worker.handle();
        let pen_backend = input_worker.pen_backend();
        let mut restarts = Restarts::default();
        let stats = Arc::new(Stats::default());
        let (idr_tx, mut idr_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let periodic_idr = self
            .cfg
            .idr_interval
            .filter(|period| !period.is_zero())
            .map(|period| {
                eprintln!("[session] periodic IDR enabled: every {period:?}");
                let tx = idr_tx.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(period).await;
                        if tx.send(()).is_err() {
                            break;
                        }
                    }
                })
            });

        let (os_topology_tx, mut os_topology_rx) = tokio::sync::mpsc::channel::<SessionTopology>(4);
        let arrangement_target = Arc::new(StdMutex::new(ArrangementTarget {
            device_name: self.cfg.monitor.device_name.clone(),
            adapter_luid: self.cfg.monitor.adapter_luid,
            full_mode: matches!(current_topology, SessionTopology::PenOnly),
        }));

        // Persistent across live topology switches and engine restarts.
        let mut reader = Some(reader);
        let mut engine: Option<Engine> = None;
        let mut dispatch: Option<tokio::task::JoinHandle<Result<ReadLoopExit, SessionError>>> =
            None;
        let mut mapping_tx: Option<Arc<tokio::sync::watch::Sender<Mapping>>> = None;
        let mut arrangement: Option<tokio::task::JoinHandle<()>> = None;
        let mut was_screen_off = false;
        let mut active_stream_started: Option<Instant> = None;
        let mut active_stream_summary: Option<String> = None;

        enum PhaseEvent {
            Done(Result<(), SessionError>),
            ReadExited(Result<ReadLoopExit, SessionError>),
            OutboundClosed(SessionError),
            GuiTopology(SessionTopology),
            OsTopology(SessionTopology),
            EngineFailed(String),
        }

        let result = 'session: loop {
            let phase_ev = match current_topology {
                SessionTopology::PenOnly => {
                    active_stream_started = None;
                    active_stream_summary = None;
                    let monitor = match finish.unless(self.resolve_physical_monitor(None)).await {
                        None => break 'session Ok(()),
                        Some(m) => m,
                    };
                    eprintln!(
                        "[session] PenOnly — capture+encode SKIPPED; pen targets {} ({}x{} at {:?})",
                        monitor.device_name, monitor.width, monitor.height, monitor.desktop_coords,
                    );
                    let rotation_deg: u32 = match monitor.rotation {
                        2 => 90,
                        3 => 180,
                        4 => 270,
                        _ => 0,
                    };
                    let mapping = Mapping {
                        target: (
                            monitor.desktop_coords.0,
                            monitor.desktop_coords.1,
                            monitor.width,
                            monitor.height,
                            rotation_deg,
                        ),
                        vscreen: virtual_screen(),
                    };
                    if dispatch.is_some() {
                        out.clear_video();
                    }
                    let hello_pc = HelloPc {
                        protocol_version: 0,
                        width: monitor.width.min(u16::MAX as u32) as u16,
                        height: monitor.height.min(u16::MAX as u32) as u16,
                        codec: match self.cfg.codec {
                            Codec::H264 => CODEC_H264,
                            Codec::Hevc => CODEC_HEVC,
                        },
                        bitrate_bps: self.cfg.bitrate_bps,
                        fps: self.cfg.fps.min(255) as u8,
                        crop_right: 0,
                        crop_bottom: 0,
                    };
                    out.send(MSG_HELLO_PC, hello_pc.encode());
                    let mut cfg_flags = CLIENT_CFG_FLAG_SCREEN_OFF;
                    if self.cfg.hud_enabled {
                        cfg_flags |= CLIENT_CFG_FLAG_HUD;
                    }
                    out.send(
                        MSG_CLIENT_CONFIG,
                        ClientConfig { flags: cfg_flags }.encode(),
                    );
                    was_screen_off = true;

                    *arrangement_target.lock().unwrap_or_else(|e| e.into_inner()) =
                        ArrangementTarget {
                            device_name: monitor.device_name.clone(),
                            adapter_luid: monitor.adapter_luid,
                            full_mode: true,
                        };
                    match (&mapping_tx, reader.take()) {
                        (Some(tx), _) => {
                            let _ = tx.send(mapping);
                        }
                        (None, Some(reader)) => {
                            notify(
                                &link.events,
                                SessionEvent::Connected {
                                    peer: link.peer.clone(),
                                    device_width: android.display_width,
                                    device_height: android.display_height,
                                    pen_backend,
                                },
                            )
                            .await;
                            let (tx, rx) = tokio::sync::watch::channel(mapping);
                            let tx = Arc::new(tx);
                            arrangement = Some(tokio::spawn(follow_arrangement(
                                arrangement_target.clone(),
                                tx.clone(),
                                has_vdd,
                                expected_topology.clone(),
                                ignore_ccd_until.clone(),
                                ccd_epoch.clone(),
                                os_topology_tx.clone(),
                            )));
                            mapping_tx = Some(tx);
                            dispatch = Some(tokio::spawn(read_loop(
                                reader,
                                out.clone(),
                                input_tx.clone(),
                                rx,
                                self.open_trace(&android, mapping.target, mapping.vscreen),
                                idr_tx.clone(),
                                link.session_start,
                                initial_disable_touch,
                                disable_touch_watch.take(),
                                android.protocol_version,
                                pressure_curve_watch.take(),
                                pen_profile_watch.take(),
                            )));
                        }
                        (None, None) => unreachable!("the reader is taken with the first phase"),
                    }

                    let read = dispatch.as_mut().expect("the read loop runs");
                    loop {
                        tokio::select! {
                            r = &mut *read => {
                                break match r {
                                    Ok(res) => PhaseEvent::ReadExited(res),
                                    Err(join_err) => PhaseEvent::Done(Err(SessionError::Io(
                                        std::io::Error::other(format!("read_loop join: {join_err}")),
                                    ))),
                                };
                            }
                            _ = out.closed() => {
                                break PhaseEvent::OutboundClosed(out.take_error().unwrap_or_else(|| {
                                    SessionError::Io(std::io::ErrorKind::BrokenPipe.into())
                                }));
                            }
                            Some(()) = idr_rx.recv() => {}
                            requested = wait_topology_change(&mut topology_watch) => {
                                if requested != current_topology {
                                    break PhaseEvent::GuiTopology(requested);
                                }
                            }
                            Some(observed) = os_topology_rx.recv() => {
                                if observed != current_topology {
                                    break PhaseEvent::OsTopology(observed);
                                }
                            }
                            _ = finish.wait() => {
                                eprintln!("[session] finish signal (PenOnly) — ending the session");
                                break PhaseEvent::Done(Ok(()));
                            }
                        }
                    }
                }
                SessionTopology::Extend | SessionTopology::Duplicate => 'video: {
                    let capture_monitor = match finish
                        .unless(self.resolve_video_monitor(
                            current_topology,
                            has_vdd,
                            vdd_instance_id.as_deref(),
                            baseline_attached.as_deref(),
                            vdd_target_res,
                            &ignore_ccd_until,
                            &ccd_epoch,
                        ))
                        .await
                    {
                        None => break 'session Ok(()),
                        Some(Ok(m)) => m,
                        Some(Err(e)) => {
                            if has_vdd {
                                if let Ok(Ok(Some(vdd_topo))) =
                                    tokio::task::spawn_blocking(query_vdd_topology).await
                                {
                                    let observed = SessionTopology::from_vdd(&vdd_topo);
                                    let expected = *expected_topology
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    if observed != expected {
                                        eprintln!(
                                            "[session] monitor resolve failed during external CCD change {expected:?} -> {observed:?}: {e}"
                                        );
                                        let prev = current_topology;
                                        *expected_topology
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner()) = observed;
                                        current_topology = observed;
                                        restarts.reset();
                                        while os_topology_rx.try_recv().is_ok() {}
                                        notify(
                                            &link.events,
                                            SessionEvent::TopologyChanged(observed),
                                        )
                                        .await;
                                        if !can_live_switch(
                                            prev,
                                            observed,
                                            dispatch.is_some(),
                                            can_restart,
                                            client_supports_live_screen_off,
                                        ) {
                                            break 'session Ok(());
                                        }
                                        continue 'session;
                                    }
                                }
                            }
                            break 'session Err(e);
                        }
                    };

                    let max_encode_size = if current_topology == SessionTopology::Duplicate {
                        resolve_duplicate_cap(self.cfg.max_encode_size, &android)
                    } else {
                        None
                    };
                    match self
                        .start_engine(link, finish, &capture_monitor, &android, max_encode_size)
                        .await
                    {
                        None => break 'session Ok(()),
                        Some(Ok(e)) => engine = Some(e),
                        Some(Err(e)) => {
                            if has_vdd {
                                if let Ok(Ok(Some(vdd_topo))) =
                                    tokio::task::spawn_blocking(query_vdd_topology).await
                                {
                                    let observed = SessionTopology::from_vdd(&vdd_topo);
                                    let expected = *expected_topology
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    if observed != expected {
                                        eprintln!(
                                            "[session] engine start failed during external CCD change {expected:?} -> {observed:?}: {e}"
                                        );
                                        let prev = current_topology;
                                        *expected_topology
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner()) = observed;
                                        current_topology = observed;
                                        restarts.reset();
                                        while os_topology_rx.try_recv().is_ok() {}
                                        notify(
                                            &link.events,
                                            SessionEvent::TopologyChanged(observed),
                                        )
                                        .await;
                                        if !can_live_switch(
                                            prev,
                                            observed,
                                            dispatch.is_some(),
                                            can_restart,
                                            client_supports_live_screen_off,
                                        ) {
                                            break 'session Ok(());
                                        }
                                        continue 'session;
                                    }
                                }
                            }
                            break 'session Err(e);
                        }
                    }

                    let running = engine.as_ref().expect("an engine is running");
                    let queue = running.packet_queue();
                    let first_pkt = match finish
                        .unless(wait_for_keyframe(&queue, Duration::from_secs(5), || {
                            running.request_idr();
                        }))
                        .await
                    {
                        None => break 'session Ok(()),
                        Some(Err(SessionError::EngineStopped(msg))) => {
                            break 'video PhaseEvent::EngineFailed(
                                running.failure().unwrap_or(msg),
                            );
                        }
                        Some(Err(e)) => break 'session Err(e),
                        Some(Ok(p)) => p,
                    };
                    let (csd0, codec_wire_id) = match running.codec() {
                        Codec::H264 => (extract_h264_nals(&first_pkt.bytes, &[7, 8]), CODEC_H264),
                        Codec::Hevc => (
                            extract_hevc_nals(&first_pkt.bytes, &[32, 33, 34]),
                            CODEC_HEVC,
                        ),
                    };
                    if csd0.is_empty() {
                        break 'session Err(SessionError::EngineStopped(
                            "first keyframe contained no codec parameter sets (SPS/PPS/VPS)".into(),
                        ));
                    }

                    if dispatch.is_some() {
                        out.clear_video();
                    }
                    let (video_w, video_h) = running.frame_size();
                    let (crop_right, crop_bottom) = running.crop();
                    let hello_pc = HelloPc {
                        protocol_version: 0,
                        width: video_w.min(u16::MAX as u32) as u16,
                        height: video_h.min(u16::MAX as u32) as u16,
                        codec: codec_wire_id,
                        bitrate_bps: self.cfg.bitrate_bps,
                        fps: self.cfg.fps.min(255) as u8,
                        crop_right,
                        crop_bottom,
                    };
                    let clear_cfg = ClientConfig {
                        flags: if self.cfg.hud_enabled {
                            CLIENT_CFG_FLAG_HUD
                        } else {
                            0
                        },
                    };
                    if dispatch.is_none() {
                        // Initial handshake: PenflowClient requires HELLO_PC first.
                        out.send(MSG_HELLO_PC, hello_pc.encode());
                        out.send(MSG_CLIENT_CONFIG, clear_cfg.encode());
                    } else {
                        // Live PenOnly -> video: clear SCREEN_OFF first so Android
                        // begins restoring its SurfaceView before HELLO_PC / VIDEO_CONFIG.
                        if was_screen_off {
                            out.send(MSG_CLIENT_CONFIG, clear_cfg.encode());
                        }
                        out.send(MSG_HELLO_PC, hello_pc.encode());
                    }
                    was_screen_off = false;
                    out.send(MSG_VIDEO_CONFIG, csd0);
                    let mut first_flags = FRAME_FLAG_KEYFRAME;
                    if first_pkt.encode_us.is_some() {
                        first_flags |= FRAME_FLAG_EXTENDED;
                    }
                    let first_vf = VideoFrame {
                        pts_ns: first_pkt.pts_ns,
                        flags: first_flags,
                        capture_us: None,
                        encode_us: first_pkt.encode_us,
                        coded: first_pkt.bytes,
                    };
                    out.send(MSG_VIDEO_FRAME, first_vf.encode());

                    active_stream_started = Some(Instant::now());
                    active_stream_summary = Some(format!(
                        "{}x{}@{} {:?}",
                        video_w,
                        video_h,
                        self.cfg.fps,
                        running.codec(),
                    ));

                    let m = running.monitor();
                    let mapping = Mapping {
                        target: (
                            m.desktop_coords.0,
                            m.desktop_coords.1,
                            m.width,
                            m.height,
                            running.frame_rotation_degrees(),
                        ),
                        vscreen: virtual_screen(),
                    };
                    *arrangement_target.lock().unwrap_or_else(|e| e.into_inner()) =
                        ArrangementTarget {
                            device_name: m.device_name.clone(),
                            adapter_luid: m.adapter_luid,
                            full_mode: false,
                        };
                    match (&mapping_tx, reader.take()) {
                        (Some(tx), _) => {
                            let _ = tx.send(mapping);
                        }
                        (None, Some(reader)) => {
                            notify(
                                &link.events,
                                SessionEvent::Connected {
                                    peer: link.peer.clone(),
                                    device_width: android.display_width,
                                    device_height: android.display_height,
                                    pen_backend,
                                },
                            )
                            .await;
                            let (tx, rx) = tokio::sync::watch::channel(mapping);
                            let tx = Arc::new(tx);
                            arrangement = Some(tokio::spawn(follow_arrangement(
                                arrangement_target.clone(),
                                tx.clone(),
                                has_vdd,
                                expected_topology.clone(),
                                ignore_ccd_until.clone(),
                                ccd_epoch.clone(),
                                os_topology_tx.clone(),
                            )));
                            mapping_tx = Some(tx);
                            dispatch = Some(tokio::spawn(read_loop(
                                reader,
                                out.clone(),
                                input_tx.clone(),
                                rx,
                                self.open_trace(&android, mapping.target, mapping.vscreen),
                                idr_tx.clone(),
                                link.session_start,
                                initial_disable_touch,
                                disable_touch_watch.take(),
                                android.protocol_version,
                                pressure_curve_watch.take(),
                                pen_profile_watch.take(),
                            )));
                        }
                        (None, None) => unreachable!("the reader is taken with the first phase"),
                    }

                    stats.frames_skipped.store(0, Ordering::Relaxed);
                    while idr_rx.try_recv().is_ok() {}
                    let stop = Arc::new(tokio::sync::Notify::new());
                    let stop_frames = Arc::new(AtomicBool::new(false));
                    let mut frame_pump = tokio::task::spawn_blocking({
                        let (queue, out, stats, stop, idr_tx) = (
                            queue.clone(),
                            out.clone(),
                            stats.clone(),
                            stop_frames.clone(),
                            idr_tx.clone(),
                        );
                        let motion = (
                            self.cfg.motion_idr_threshold_bytes,
                            self.cfg.motion_idr_min_interval,
                        );
                        move || frame_pump(queue, out, stats, stop, idr_tx, motion.0, motion.1)
                    });
                    let mut telemetry_pump = tokio::spawn(telemetry_pump(
                        out.clone(),
                        stats.clone(),
                        queue.clone(),
                        stop.clone(),
                    ));
                    let read = dispatch.as_mut().expect("the read loop runs");
                    let ev = loop {
                        tokio::select! {
                            r = &mut frame_pump => {
                                break match r {
                                    Ok(true) => PhaseEvent::EngineFailed(
                                        running.failure().unwrap_or_else(|| {
                                            "video packet queue closed unexpectedly".into()
                                        }),
                                    ),
                                    Ok(false) => PhaseEvent::OutboundClosed(
                                        out.take_error().unwrap_or_else(|| {
                                            SessionError::Io(std::io::ErrorKind::BrokenPipe.into())
                                        }),
                                    ),
                                    Err(join_err) => {
                                        PhaseEvent::EngineFailed(format!("frame_pump join: {join_err}"))
                                    }
                                };
                            }
                            r = &mut *read => {
                                break match r {
                                    Ok(res) => PhaseEvent::ReadExited(res),
                                    Err(join_err) => PhaseEvent::Done(Err(SessionError::Io(
                                        std::io::Error::other(format!("read_loop join: {join_err}")),
                                    ))),
                                };
                            }
                            _ = out.closed() => {
                                break PhaseEvent::OutboundClosed(out.take_error().unwrap_or_else(|| {
                                    SessionError::Io(std::io::ErrorKind::BrokenPipe.into())
                                }));
                            }
                            Some(()) = idr_rx.recv() => running.request_idr(),
                            requested = wait_topology_change(&mut topology_watch) => {
                                if requested != current_topology {
                                    break PhaseEvent::GuiTopology(requested);
                                }
                            }
                            Some(observed) = os_topology_rx.recv() => {
                                if observed != current_topology {
                                    break PhaseEvent::OsTopology(observed);
                                }
                            }
                            _ = finish.wait() => {
                                eprintln!("[session] finish signal — ending the session");
                                break PhaseEvent::Done(Ok(()));
                            }
                        }
                    };
                    stop.notify_waiters();
                    stop_frames.store(true, Ordering::Release);
                    if !frame_pump.is_finished()
                        && tokio::time::timeout(Duration::from_millis(500), &mut frame_pump)
                            .await
                            .is_err()
                    {
                        frame_pump.abort();
                    }
                    if !telemetry_pump.is_finished()
                        && tokio::time::timeout(Duration::from_millis(500), &mut telemetry_pump)
                            .await
                            .is_err()
                    {
                        telemetry_pump.abort();
                    }
                    ev
                }
            };

            match phase_ev {
                PhaseEvent::Done(r) => break r,
                PhaseEvent::ReadExited(Ok(ReadLoopExit::CleanGoodbye)) => break Ok(()),
                PhaseEvent::ReadExited(Ok(ReadLoopExit::AbruptEof)) => {
                    if let (Some(started), Some(summary)) =
                        (active_stream_started.take(), active_stream_summary.take())
                    {
                        notify(
                            &link.events,
                            SessionEvent::ClientDroppedAbruptly {
                                stream_age: started.elapsed(),
                                stream_summary: summary,
                            },
                        )
                        .await;
                    }
                    break Ok(());
                }
                PhaseEvent::ReadExited(Err(e)) => break Err(e),
                PhaseEvent::OutboundClosed(err) => {
                    // Give read_loop a brief window to finish reading an already-queued
                    // fatal MSG_ANDROID_GOODBYE or abrupt socket EOF (Item #6) so a
                    // racing write BrokenPipe does not mask decoder crash reporting.
                    if let Some(read) = dispatch.as_mut() {
                        if let Ok(join_res) =
                            tokio::time::timeout(Duration::from_millis(150), &mut *read).await
                        {
                            match join_res {
                                Ok(Ok(ReadLoopExit::CleanGoodbye)) => break Ok(()),
                                Ok(Ok(ReadLoopExit::AbruptEof)) => {
                                    if let (Some(started), Some(summary)) =
                                        (active_stream_started.take(), active_stream_summary.take())
                                    {
                                        notify(
                                            &link.events,
                                            SessionEvent::ClientDroppedAbruptly {
                                                stream_age: started.elapsed(),
                                                stream_summary: summary,
                                            },
                                        )
                                        .await;
                                    }
                                    break Ok(());
                                }
                                Ok(Err(e @ SessionError::ClientFatal(_))) => break Err(e),
                                _ => {}
                            }
                        }
                    }
                    break Err(err);
                }
                PhaseEvent::GuiTopology(requested) => {
                    eprintln!(
                        "[session] GUI requested topology switch {current_topology:?} -> {requested:?}"
                    );
                    if let Some(old) = engine.take() {
                        let _ = tokio::task::spawn_blocking(move || old.stop()).await;
                    }
                    out.clear_video();
                    active_stream_started = None;
                    active_stream_summary = None;
                    if !can_live_switch(
                        current_topology,
                        requested,
                        dispatch.is_some(),
                        can_restart,
                        client_supports_live_screen_off,
                    ) {
                        eprintln!(
                            "[session] tablet protocol {} does not support live switch to {requested:?}; reconnecting",
                            android.protocol_version
                        );
                        break Ok(());
                    }
                    *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) = requested;
                    if has_vdd {
                        ccd_epoch.fetch_add(1, Ordering::AcqRel);
                        *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner()) =
                            Instant::now() + Duration::from_millis(750);
                        let target_dev = self.cfg.target_monitor_device.clone();
                        let apply_res = finish
                            .unless(tokio::task::spawn_blocking(move || {
                                apply_vdd_topology(requested.to_vdd(), target_dev.as_deref())
                            }))
                            .await;
                        ccd_epoch.fetch_add(1, Ordering::AcqRel);
                        *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner()) =
                            Instant::now() + Duration::from_millis(750);
                        match apply_res {
                            None => break Ok(()),
                            Some(Ok(Ok(()))) => {}
                            Some(Ok(Err(e))) => {
                                eprintln!(
                                    "[session] apply_vdd_topology({requested:?}) failed: {e}"
                                );
                                if let Ok(Ok(Some(actual))) =
                                    tokio::task::spawn_blocking(query_vdd_topology).await
                                {
                                    *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) =
                                        SessionTopology::from_vdd(&actual);
                                }
                            }
                            Some(Err(e)) => {
                                eprintln!("[session] apply_vdd_topology join failed: {e}");
                                if let Ok(Ok(Some(actual))) =
                                    tokio::task::spawn_blocking(query_vdd_topology).await
                                {
                                    *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) =
                                        SessionTopology::from_vdd(&actual);
                                }
                            }
                        }
                    }
                    current_topology = requested;
                    restarts.reset();
                    while os_topology_rx.try_recv().is_ok() {}
                    // NEVER emit TopologyChanged for Penflow-initiated switches.
                    continue;
                }
                PhaseEvent::OsTopology(observed) => {
                    eprintln!(
                        "[session] Windows CCD topology changed externally: {current_topology:?} -> {observed:?}"
                    );
                    if let Some(old) = engine.take() {
                        let _ = tokio::task::spawn_blocking(move || old.stop()).await;
                    }
                    out.clear_video();
                    active_stream_started = None;
                    active_stream_summary = None;
                    let prev = current_topology;
                    *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) = observed;
                    current_topology = observed;
                    restarts.reset();
                    while os_topology_rx.try_recv().is_ok() {}
                    notify(&link.events, SessionEvent::TopologyChanged(observed)).await;
                    if !can_live_switch(
                        prev,
                        observed,
                        dispatch.is_some(),
                        can_restart,
                        client_supports_live_screen_off,
                    ) {
                        break Ok(());
                    }
                    continue;
                }
                PhaseEvent::EngineFailed(why) => {
                    if let Some(old) = engine.take() {
                        let _ = tokio::task::spawn_blocking(move || old.stop()).await;
                    }
                    out.clear_video();
                    active_stream_started = None;
                    active_stream_summary = None;
                    // Query Windows CCD immediately rather than waiting for the 500 ms poller.
                    if has_vdd {
                        if let Ok(Ok(Some(vdd_topo))) =
                            tokio::task::spawn_blocking(query_vdd_topology).await
                        {
                            let observed = SessionTopology::from_vdd(&vdd_topo);
                            let expected =
                                *expected_topology.lock().unwrap_or_else(|e| e.into_inner());
                            if observed != expected {
                                eprintln!(
                                    "[session] engine stopped ({why}) due to external CCD change {expected:?} -> {observed:?}"
                                );
                                let prev = current_topology;
                                *expected_topology.lock().unwrap_or_else(|e| e.into_inner()) =
                                    observed;
                                current_topology = observed;
                                restarts.reset();
                                while os_topology_rx.try_recv().is_ok() {}
                                notify(&link.events, SessionEvent::TopologyChanged(observed)).await;
                                if !can_live_switch(
                                    prev,
                                    observed,
                                    dispatch.is_some(),
                                    can_restart,
                                    client_supports_live_screen_off,
                                ) {
                                    break Ok(());
                                }
                                continue;
                            }
                        }
                    }
                    if !can_restart {
                        eprintln!("[session] engine stopped: {why}");
                        break Err(SessionError::EngineStopped(why));
                    }
                    if !restarts.allow() {
                        eprintln!(
                            "[session] engine stopped: {why}; {MAX_RESTARTS} restarts in {RESTART_WINDOW:?} already, giving up"
                        );
                        break Err(SessionError::EngineStopped(why));
                    }
                    eprintln!(
                        "[session] engine stopped: {why}; re-resolving display and starting a new stream"
                    );
                    continue;
                }
            }
        };

        // Tell the tablet first: stopping the engine can take a moment.
        link.out.goodbye();
        if let Some(old) = engine.take() {
            let _ = tokio::task::spawn_blocking(move || old.stop()).await;
        }
        // Stop the read loop before the injector goes: its Drop releases
        // held keys and buttons and lifts the pen while the target monitor
        // still exists. (A finished task must not be awaited again.)
        if let Some(mut read) = dispatch {
            if !read.is_finished() {
                read.abort();
                let _ = (&mut read).await;
            }
        }
        for task in [periodic_idr, arrangement].into_iter().flatten() {
            task.abort();
        }
        input_worker.shutdown().await;
        result
    }
}

/// What every stage of a connected session shares.
struct Link {
    out: Outbound,
    peer: String,
    events: Option<tokio::sync::mpsc::Sender<SessionEvent>>,
    session_start: Instant,
}

/// Where pen input lands: the target display (`x, y, w, h,
/// rotation_deg` in desktop pixels) and the virtual screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mapping {
    target: (i32, i32, u32, u32, u32),
    vscreen: (i32, i32, u32, u32),
}

/// How often the display arrangement is checked.
const ARRANGEMENT_POLL: Duration = Duration::from_millis(500);

/// Current display tracked by [`follow_arrangement`].
#[derive(Clone, Debug)]
struct ArrangementTarget {
    device_name: String,
    adapter_luid: i64,
    full_mode: bool,
}

/// Follow the display arrangement and, when VDD is active, watch Windows CCD
/// for external topology changes (Win+P / Display Settings).
///
/// Moving a display or changing the primary moves the target's desktop corner
/// and the virtual screen without a mode change, so the capture carries on
/// and only the pen mapping has to follow. When `full_mode` is true
/// (`PenOnly`), size and rotation are tracked too because there is no video
/// stream restart.
async fn follow_arrangement(
    target: Arc<StdMutex<ArrangementTarget>>,
    mapping: Arc<tokio::sync::watch::Sender<Mapping>>,
    has_vdd: bool,
    expected_topology: Arc<StdMutex<SessionTopology>>,
    ignore_ccd_until: Arc<StdMutex<Instant>>,
    ccd_epoch: Arc<AtomicU64>,
    os_topology_tx: tokio::sync::mpsc::Sender<SessionTopology>,
) {
    let mut tick = tokio::time::interval(ARRANGEMENT_POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await; // skip immediate first tick
    loop {
        tick.tick().await;
        if mapping.is_closed() {
            return;
        }
        let current = target.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if current.full_mode {
            let dev = current.device_name.clone();
            let adapter_luid = current.adapter_luid;
            if let Ok(Ok(mons)) = tokio::task::spawn_blocking(Engine::list_monitors).await {
                if let Some(mon) = mons.into_iter().find(|m| {
                    m.adapter_luid == adapter_luid && m.device_name.eq_ignore_ascii_case(&dev)
                }) {
                    let rot_deg: u32 = match mon.rotation {
                        2 => 90,
                        3 => 180,
                        4 => 270,
                        _ => 0,
                    };
                    let next = Mapping {
                        target: (
                            mon.desktop_coords.0,
                            mon.desktop_coords.1,
                            mon.width,
                            mon.height,
                            rot_deg,
                        ),
                        vscreen: virtual_screen(),
                    };
                    mapping.send_if_modified(|m| {
                        if *m == next {
                            return false;
                        }
                        eprintln!(
                            "[session] PenOnly display changed: {} now {:?}, virtual screen {:?}",
                            current.device_name, next.target, next.vscreen
                        );
                        *m = next;
                        true
                    });
                }
            }
        } else if let Some((x, y)) = penflow_core::monitors::desktop_origin(&current.device_name) {
            let vscreen = virtual_screen();
            mapping.send_if_modified(|m| {
                let moved = m.rearrange((x, y), vscreen);
                if moved {
                    eprintln!(
                        "[session] display arrangement changed: {} now at ({x}, {y}), virtual screen {vscreen:?}",
                        current.device_name
                    );
                }
                moved
            });
        }

        if has_vdd {
            let epoch_before = ccd_epoch.load(Ordering::Acquire);
            let settle_until = *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner());
            if Instant::now() >= settle_until {
                if let Ok(Ok(Some(vdd_topo))) =
                    tokio::task::spawn_blocking(query_vdd_topology).await
                {
                    // Discard results captured concurrently with a Penflow CCD mutation.
                    let settle_after = *ignore_ccd_until.lock().unwrap_or_else(|e| e.into_inner());
                    if ccd_epoch.load(Ordering::Acquire) == epoch_before
                        && Instant::now() >= settle_after
                    {
                        let observed = SessionTopology::from_vdd(&vdd_topo);
                        let expected = *expected_topology.lock().unwrap_or_else(|e| e.into_inner());
                        if observed != expected {
                            let _ = os_topology_tx.try_send(observed);
                        }
                    }
                }
            }
        }
    }
}

/// Whether the connected tablet supports switching `prev -> next` in place
/// without tearing down the session and reconnecting.
fn can_live_switch(
    prev: SessionTopology,
    next: SessionTopology,
    has_started_stream: bool,
    can_restart: bool,
    client_supports_live_screen_off: bool,
) -> bool {
    if !has_started_stream {
        return true;
    }
    let crossing_pen_only =
        matches!(prev, SessionTopology::PenOnly) || matches!(next, SessionTopology::PenOnly);
    if crossing_pen_only {
        client_supports_live_screen_off
    } else {
        can_restart
    }
}

/// True for synthetic test/simulator monitors (e.g. `penflow-sim`'s
/// `fake_monitor`), which are never attached to DXGI and must not be
/// replaced by the host's live physical display during re-enumeration.
///
/// Excludes `SessionConfig::default()` / `stub_monitor()` placeholders
/// (`width == 0 || height == 0` or empty `device_name`) and real DXGI
/// outputs (`attached_to_desktop == true` or non-zero `adapter_luid`).
fn is_synthetic_monitor(m: &MonitorInfo) -> bool {
    !m.attached_to_desktop
        && m.adapter_luid == 0
        && m.width > 0
        && m.height > 0
        && !m.device_name.is_empty()
}

fn pick_target_physical_monitor(
    monitors: &[MonitorInfo],
    target_device: Option<&str>,
    fallback: &MonitorInfo,
) -> MonitorInfo {
    let want = target_device.map(str::trim).filter(|s| !s.is_empty());
    if want.is_none() && is_synthetic_monitor(fallback) {
        return fallback.clone();
    }
    let usable: Vec<&MonitorInfo> = monitors
        .iter()
        .filter(|m| m.attached_to_desktop && !m.adapter_is_software && !m.looks_virtual)
        .collect();
    if let Some(want) = want {
        if let Some(m) = usable
            .iter()
            .find(|m| m.device_name.eq_ignore_ascii_case(want))
        {
            return (*m).clone();
        }
    }
    if let Some(m) = usable
        .iter()
        .find(|m| m.desktop_coords.0 == 0 && m.desktop_coords.1 == 0)
    {
        return (*m).clone();
    }
    if let Some(m) = usable.first() {
        return (*m).clone();
    }
    monitors
        .iter()
        .find(|m| {
            m.adapter_luid == fallback.adapter_luid
                && m.device_name.eq_ignore_ascii_case(&fallback.device_name)
        })
        .cloned()
        .unwrap_or_else(|| fallback.clone())
}

impl Mapping {
    /// Move the target to `origin` inside `vscreen`, keeping its size and
    /// rotation. `false` if nothing changed.
    fn rearrange(&mut self, origin: (i32, i32), vscreen: (i32, i32, u32, u32)) -> bool {
        if (self.target.0, self.target.1) == origin && self.vscreen == vscreen {
            return false;
        }
        (self.target.0, self.target.1) = origin;
        self.vscreen = vscreen;
        true
    }
}

/// Minimal lifecycle surface over [`VddController`] so the disable → write XML
/// → snapshot → enable reload sequence is directly unit-testable.
trait VddLifecycle {
    fn friendly_name(&self) -> &str;
    fn instance_id(&self) -> &str;
    fn is_disabled(&self) -> Result<bool, VddError>;
    fn disable(&mut self) -> Result<(), VddError>;
    fn enable(&mut self) -> Result<(), VddError>;
}

impl VddLifecycle for VddController {
    fn friendly_name(&self) -> &str {
        VddController::friendly_name(self)
    }

    fn instance_id(&self) -> &str {
        VddController::instance_id(self)
    }

    fn is_disabled(&self) -> Result<bool, VddError> {
        VddController::is_disabled(self)
    }

    fn disable(&mut self) -> Result<(), VddError> {
        VddController::disable(self)
    }

    fn enable(&mut self) -> Result<(), VddError> {
        VddController::enable(self)
    }
}

/// Disable any stale-enabled VDD **before** rewriting `vdd_settings.xml`, then
/// snapshot attached monitors and enable the device so MttVDD always reloads
/// resolution and `<gpu><friendlyname>` cleanly on startup.
///
/// Returns `None` if `cancel` was signalled before completion.
fn prepare_and_enable_vdd<V, Snapshot>(
    v: &mut V,
    cancel: &AtomicBool,
    prepare: Option<VddSettingsWriter>,
    vdd_target_res: Option<(u32, u32)>,
    snapshot: Snapshot,
) -> Option<Result<Vec<String>, SessionError>>
where
    V: VddLifecycle,
    Snapshot: FnOnce() -> Result<Vec<String>, VddError>,
{
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    match v.is_disabled() {
        Ok(false) => {
            eprintln!(
                "[session] VDD '{}' ({}) is already enabled; disabling before rewriting vdd_settings.xml so MttVDD reloads resolution and GPU friendlyname",
                v.friendly_name(),
                v.instance_id()
            );
            if let Err(e) = v.disable() {
                return Some(Err(SessionError::from(e)));
            }
        }
        Ok(true) => {}
        Err(e) => {
            eprintln!(
                "[session] could not query VDD '{}' ({}) enabled state ({e}); proceeding with settings write and enable",
                v.friendly_name(),
                v.instance_id()
            );
        }
    }
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    if let (Some(prepare), Some((w, h))) = (prepare, vdd_target_res) {
        if let Err(e) = (prepare.0)(w, h) {
            return Some(Err(SessionError::Io(std::io::Error::other(format!(
                "VDD settings update failed for {w}x{h}: {e}"
            )))));
        }
    }
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let enabled = snapshot().and_then(|baseline| {
        v.enable()?;
        Ok(baseline)
    });
    Some(enabled.map_err(SessionError::from))
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Logs a repeating failure at most every few seconds, with a count of
/// the ones in between: a pen sample fails 120 times a second while, say,
/// the secure desktop is up.
#[derive(Default)]
struct ErrorLog {
    last: Option<Instant>,
    suppressed: u32,
}

impl ErrorLog {
    const EVERY: Duration = Duration::from_secs(5);

    fn report(&mut self, what: &str, e: &dyn std::fmt::Debug) {
        if self.last.is_some_and(|t| t.elapsed() < Self::EVERY) {
            self.suppressed += 1;
            return;
        }
        if self.suppressed > 0 {
            eprintln!(
                "[read_loop] {what} failed: {e:?} ({} more since the last report)",
                self.suppressed
            );
        } else {
            eprintln!("[read_loop] {what} failed: {e:?}");
        }
        self.last = Some(Instant::now());
        self.suppressed = 0;
    }
}

async fn notify(events: &Option<tokio::sync::mpsc::Sender<SessionEvent>>, ev: SessionEvent) {
    if let Some(tx) = events {
        let _ = tx.send(ev).await;
    }
}

/// The caller's request to wrap up (GUI Pause). Waiting is cancel-safe and
/// stays finished once it fired. A dropped sender counts as a request.
struct Finish {
    rx: Option<tokio::sync::oneshot::Receiver<()>>,
    done: bool,
}

impl Finish {
    fn new(rx: Option<tokio::sync::oneshot::Receiver<()>>) -> Self {
        Self { rx, done: false }
    }

    async fn wait(&mut self) {
        if self.done {
            return;
        }
        match self.rx.as_mut() {
            Some(rx) => {
                let _ = rx.await;
                self.done = true;
            }
            None => std::future::pending().await,
        }
    }

    /// Run one step unless the caller asks to finish first (`None`).
    async fn unless<T>(&mut self, step: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            r = step => Some(r),
            _ = self.wait() => None,
        }
    }
}

/// Helper for Duplicate resolution `Auto (Native)`.
fn resolve_duplicate_cap(
    cap: Option<DuplicateEncodeCap>,
    android: &HelloAndroid,
) -> Option<(u32, u32)> {
    match cap? {
        DuplicateEncodeCap::Fixed(w, h) => Some((w, h)),
        DuplicateEncodeCap::Native => {
            let w = u32::from(android.display_width);
            let h = u32::from(android.display_height);
            (w >= 2 && h >= 2).then_some((w, h))
        }
    }
}

/// Trim a requested virtual-display height proportionally to the tablet's
/// reserved top strip (`top_inset_px`), aligned down to mod-8 for legacy
/// clients (`align_mod8 == true`) or mod-2 for crop-aware clients that pad
/// up to mod-8 in the encoder (`align_mod8 == false`).
///
/// Leaves the resolution unchanged when `top_inset_px == 0`, panel dimensions
/// are invalid, or the requested aspect ratio is already wide enough to fit
/// below the top strip without sidebars (e.g. 16:9 on a 3:2 tablet).
fn adjust_resolution_for_top_inset(
    req_w: u32,
    req_h: u32,
    panel_w: u16,
    panel_h: u16,
    top_inset_px: u16,
    align_mod8: bool,
) -> (u32, u32) {
    if top_inset_px == 0 || panel_w == 0 || panel_h <= top_inset_px {
        return (req_w, req_h);
    }
    let usable_h = (panel_h - top_inset_px) as u64;
    let max_h = (req_w as u64 * usable_h) / panel_w as u64;
    if (req_h as u64) <= max_h {
        return (req_w, req_h);
    }
    let mask = if align_mod8 { !7u64 } else { !1u64 };
    let aligned = ((max_h & mask) as u32).min(req_h);
    if aligned < 240 {
        return (req_w, req_h);
    }
    (req_w, aligned)
}

/// Codecs to try, best first: the configured one, then the other if the
/// tablet decodes it. A tablet that decodes only the other codec gets only
/// that one; caps of 0 (unknown) keep the configured codec.
fn codec_order(preferred: Codec, caps: u8) -> Vec<Codec> {
    let bit = |c: Codec| match c {
        Codec::H264 => CODEC_CAPS_H264,
        Codec::Hevc => CODEC_CAPS_HEVC,
    };
    let other = match preferred {
        Codec::Hevc => Codec::H264,
        Codec::H264 => Codec::Hevc,
    };
    let decodes = |c: Codec| caps & bit(c) != 0;
    match (caps == 0, decodes(preferred), decodes(other)) {
        (true, ..) => vec![preferred],
        (false, false, true) => vec![other],
        (false, _, true) => vec![preferred, other],
        _ => vec![preferred],
    }
}

async fn wait_for_keyframe(
    queue: &Arc<penflow_core::packet_queue::PacketQueue<EncodedPacket>>,
    timeout: Duration,
    mut request_idr: impl FnMut(),
) -> Result<EncodedPacket, SessionError> {
    let trace = std::env::var_os("PENFLOW_PIPELINE_TRACE").is_some();
    let start = Instant::now();
    let deadline = start + timeout;
    let mut popped_total: u32 = 0;
    let mut idr_requests: u32 = 0;
    let mut last_idr_req: Option<Instant> = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let slice = remaining.min(Duration::from_millis(100));
        let q = queue.clone();
        let pkt = tokio::task::spawn_blocking(move || q.pop_timeout(slice))
            .await
            .map_err(|e| std::io::Error::other(format!("blocking pop join: {e}")))?;
        match pkt {
            Some(p) => {
                popped_total += 1;
                if p.is_keyframe {
                    if trace || idr_requests > 0 {
                        eprintln!(
                            "[wait_for_keyframe] got keyframe after {:.2}s, total={}, idr_requests={}",
                            start.elapsed().as_secs_f64(),
                            popped_total,
                            idr_requests
                        );
                    }
                    return Ok(p);
                }
                // Drop non-keyframes that arrived before an IDR and ask the
                // engine for a fresh keyframe (retrying periodically in case
                // an earlier request was coalesced).
                let need_idr = match last_idr_req {
                    None => {
                        eprintln!(
                            "[wait_for_keyframe] first packet was not a keyframe (likely evicted before wait); requesting IDR"
                        );
                        true
                    }
                    Some(t) => t.elapsed() >= RESYNC_IDR_RETRY,
                };
                if need_idr {
                    request_idr();
                    last_idr_req = Some(Instant::now());
                    idr_requests += 1;
                }
            }
            None if queue.stats().closed => {
                return Err(SessionError::EngineStopped(
                    "video packet queue closed before first keyframe".into(),
                ));
            }
            None => {
                if let Some(t) = last_idr_req {
                    if t.elapsed() >= RESYNC_IDR_RETRY {
                        request_idr();
                        last_idr_req = Some(Instant::now());
                        idr_requests += 1;
                    }
                }
            }
        }
    }
    eprintln!(
        "[wait_for_keyframe] TIMEOUT after {:?}: popped {} non-keyframe packets, idr_requests={}, queue depth on exit: {}",
        timeout,
        popped_total,
        idr_requests,
        queue.stats().depth
    );
    Err(SessionError::NoKeyframe(timeout))
}

/// Moves packets from the engine's queue to the writer. Runs on its own
/// blocking thread for the whole stream (the queue blocks), and ends when
/// the queue closes (the engine stopped), the writer ends, or `stop` is set.
/// Returns `true` when the packet queue closed, `false` otherwise.
#[allow(clippy::too_many_arguments)]
fn frame_pump(
    queue: Arc<penflow_core::packet_queue::PacketQueue<EncodedPacket>>,
    out: Outbound,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    idr_tx: tokio::sync::mpsc::UnboundedSender<()>,
    motion_idr_threshold_bytes: Option<usize>,
    motion_idr_min_interval: Duration,
) -> bool {
    let mut last_motion_idr: Option<Instant> = None;
    // Set when overflow dropped frames: everything up to the next keyframe
    // references a frame the tablet never got, so it would smear the
    // picture until the encoder's next natural IDR. Skip it instead (the
    // tablet holds the last good frame) and ask for an IDR right away.
    let mut resync_since: Option<Instant> = None;
    let mut last_resync_idr: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        let (pkt, gap) = match queue.pop_timeout_marked(Duration::from_millis(200)) {
            Some(p) => p,
            // Closed = the producer is gone for good (engine stopped or
            // failed); an open, empty queue just means no new frame yet.
            None if queue.stats().closed => return true,
            None => continue,
        };
        if pkt.is_keyframe {
            if let Some(since) = resync_since.take() {
                eprintln!(
                    "[frame_pump] resynced on a keyframe after {:?}",
                    since.elapsed()
                );
            }
        } else {
            if gap && resync_since.is_none() {
                eprintln!(
                    "[frame_pump] frames dropped (consumer too slow); skipping to the next keyframe"
                );
                resync_since = Some(Instant::now());
                last_resync_idr = None;
            }
            if resync_since.is_some() {
                // The engine coalesces requests; re-ask now and then in
                // case one was swallowed by a pending IDR.
                if last_resync_idr.map_or(true, |t| t.elapsed() >= RESYNC_IDR_RETRY) {
                    let _ = idr_tx.send(());
                    last_resync_idr = Some(Instant::now());
                }
                stats.frames_skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        }
        let is_keyframe = pkt.is_keyframe;
        let coded_len = pkt.bytes.len();
        let encode_us = pkt.encode_us;
        let mut flags = if is_keyframe { FRAME_FLAG_KEYFRAME } else { 0 };
        if encode_us.is_some() {
            flags |= FRAME_FLAG_EXTENDED;
        }
        let vf = VideoFrame {
            pts_ns: pkt.pts_ns,
            flags,
            capture_us: None,
            encode_us,
            coded: pkt.bytes,
        };
        // Waits while the previous frame is still waiting to be written;
        // meanwhile the packet queue drops and we resync above.
        if stop.load(Ordering::Acquire) {
            return false;
        }
        if !out.video_blocking(vf.encode_message()) {
            return false;
        }
        if let Some(threshold) = motion_idr_threshold_bytes {
            if !is_keyframe
                && coded_len >= threshold
                && last_motion_idr.map_or(true, |t| t.elapsed() >= motion_idr_min_interval)
            {
                eprintln!(
                    "[frame_pump] large P-frame ({} B >= {} B); requesting recovery IDR",
                    coded_len, threshold
                );
                let _ = idr_tx.send(());
                last_motion_idr = Some(Instant::now());
            }
        }
        stats.frames.fetch_add(1, Ordering::Relaxed);
        if let Some(us) = encode_us {
            stats.record_encode_us(us);
        }
    }
    false
}

async fn telemetry_pump(
    out: Outbound,
    stats: Arc<Stats>,
    queue: Arc<penflow_core::packet_queue::PacketQueue<EncodedPacket>>,
    stop: Arc<tokio::sync::Notify>,
) {
    let mut prev_dropped_overflow = queue.stats().dropped_overflow;
    let mut interval = tokio::time::interval(Duration::from_secs(1));
    interval.tick().await; // skip the immediate first tick
    loop {
        tokio::select! {
            _ = stop.notified() => return,
            _ = interval.tick() => {
                let frames = stats.frames.swap(0, Ordering::Relaxed);
                let queue_stats = queue.stats();
                let cur_overflow = queue_stats.dropped_overflow;
                let overflow_delta = cur_overflow.saturating_sub(prev_dropped_overflow);
                prev_dropped_overflow = cur_overflow;
                let skipped_delta = stats.frames_skipped.swap(0, Ordering::Relaxed) as u64;
                let dropped = overflow_delta
                    .saturating_add(skipped_delta)
                    .min(u32::MAX as u64) as u32;
                let depth = queue_stats.depth.min(u8::MAX as usize) as u8;
                let (encode_us_avg, encode_us_p99) = stats.encode_us_summary();
                let t = Telemetry {
                    frames,
                    dropped,
                    capture_us_avg: 0,
                    encode_us_avg,
                    encode_us_p99,
                    queue_depth: depth,
                };
                out.send(MSG_TELEMETRY, t.encode());
            }
        }
    }
}

/// Virtual-screen rect `(x, y, w, h)`. Re-polled every `ARRANGEMENT_POLL`
/// by `follow_arrangement` so topology moves update input mapping live.
fn virtual_screen() -> (i32, i32, u32, u32) {
    #[cfg(windows)]
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1) as u32,
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1) as u32,
        )
    }
    #[cfg(not(windows))]
    (0, 0, 1, 1)
}

const INPUT_QUEUE_CAPACITY: usize = 512;

enum InputItem {
    Pen(PenSample),
    Touch(Vec<TouchPoint>),
}

#[derive(Default)]
struct InputMailbox {
    queue: VecDeque<InputItem>,
    pending_profile: Option<penflow_core::inject::binding::PenButtonProfile>,
    pending_curve: Option<penflow_core::inject::pressure::PressureCurve>,
    stop: bool,
}

#[derive(Clone)]
struct InputHandle {
    shared: Arc<(StdMutex<InputMailbox>, Condvar)>,
}

impl InputHandle {
    fn push_pen(&self, sample: PenSample, errors: &mut ErrorLog) {
        let (lock, cv) = &*self.shared;
        let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
        if m.queue.len() >= INPUT_QUEUE_CAPACITY {
            // Never block read_loop/READ_IDLE_TIMEOUT on a stalled HID driver.
            if let Some(pos) = m
                .queue
                .iter()
                .position(|item| matches!(item, InputItem::Pen(s) if s.in_range))
            {
                m.queue.remove(pos);
                errors.report(
                    "input queue",
                    &"dropped buffered pen sample (worker stalled)",
                );
            } else {
                m.queue.pop_front();
                errors.report("input queue", &"dropped oldest input item (worker stalled)");
            }
        }
        m.queue.push_back(InputItem::Pen(sample));
        cv.notify_one();
    }

    fn push_touch(&self, snapshot: Vec<TouchPoint>, errors: &mut ErrorLog) {
        let (lock, cv) = &*self.shared;
        let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
        if m.queue.len() >= INPUT_QUEUE_CAPACITY {
            m.queue.pop_front();
            errors.report("input queue", &"dropped oldest input item (worker stalled)");
        }
        m.queue.push_back(InputItem::Touch(snapshot));
        cv.notify_one();
    }

    fn set_profile(&self, profile: penflow_core::inject::binding::PenButtonProfile) {
        let (lock, cv) = &*self.shared;
        let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
        m.pending_profile = Some(profile);
        cv.notify_one();
    }

    fn set_curve(&self, curve: penflow_core::inject::pressure::PressureCurve) {
        let (lock, cv) = &*self.shared;
        let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
        m.pending_curve = Some(curve);
        cv.notify_one();
    }
}

/// Dedicated OS thread owning `InputInjector` so blocking Win32/HID calls
/// never stall Tokio worker threads or `read_loop`'s idle timeout.
struct InputWorker {
    shared: Arc<(StdMutex<InputMailbox>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
    backend: PenBackendKind,
}

impl InputWorker {
    fn spawn(mut injector: InputInjector) -> Result<Self, SessionError> {
        let backend = injector.pen_backend();
        let shared = Arc::new((StdMutex::new(InputMailbox::default()), Condvar::new()));
        let worker_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("penflow-input".into())
            .spawn(move || {
                let (mut pen_errors, mut touch_errors) = (ErrorLog::default(), ErrorLog::default());
                let (lock, cv) = &*worker_shared;
                loop {
                    let (profile, curve, item, stop) = {
                        let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while m.pending_profile.is_none()
                            && m.pending_curve.is_none()
                            && m.queue.is_empty()
                            && !m.stop
                        {
                            m = cv.wait(m).unwrap_or_else(|e| e.into_inner());
                        }
                        (
                            m.pending_profile.take(),
                            m.pending_curve.take(),
                            m.queue.pop_front(),
                            m.stop,
                        )
                    };
                    if let Some(p) = profile {
                        injector.set_pen_profile(p);
                    }
                    if let Some(c) = curve {
                        injector.set_pressure_curve(c);
                    }
                    match item {
                        Some(InputItem::Pen(sample)) => {
                            if let Err(e) = injector.inject_pen(&sample) {
                                pen_errors.report("pen inject", &e);
                            }
                        }
                        Some(InputItem::Touch(snapshot)) => {
                            if let Err(e) = injector.inject_touch(&snapshot) {
                                touch_errors.report("touch inject", &e);
                            }
                        }
                        None if stop => break,
                        None => {}
                    }
                }
                drop(injector);
            })
            .map_err(|e| {
                SessionError::Io(std::io::Error::other(format!("spawn input worker: {e}")))
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
            backend,
        })
    }

    fn handle(&self) -> InputHandle {
        InputHandle {
            shared: self.shared.clone(),
        }
    }

    fn pen_backend(&self) -> PenBackendKind {
        self.backend
    }

    async fn shutdown(mut self) {
        {
            let (lock, cv) = &*self.shared;
            let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
            m.stop = true;
            cv.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = thread.join();
            })
            .await;
        }
    }
}

impl Drop for InputWorker {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        let mut m = lock.lock().unwrap_or_else(|e| e.into_inner());
        m.stop = true;
        cv.notify_all();
    }
}

/// Pass on a held `leave` before the read loop ends.
fn flush_leave(
    filter: &mut LeaveFilter,
    input: &InputHandle,
    coords: &AffineTransform,
    vscreen: (i32, i32, u32, u32),
    errors: &mut ErrorLog,
) {
    if let Some(leave) = filter.flush() {
        enqueue_pen_event(input, &leave, coords, vscreen, errors);
    }
}

fn enqueue_pen_event(
    input: &InputHandle,
    ev: &PenEvent,
    coords: &AffineTransform,
    vscreen: (i32, i32, u32, u32),
    errors: &mut ErrorLog,
) {
    let sample = pen_sample_from_event(ev, coords, vscreen);
    input.push_pen(sample, errors);
}

/// Wire pen event → injector sample. Pure, so trace replay maps events
/// exactly like a live session.
///
/// `x`/`y` are desktop pixels for the synthetic-pointer path; the VMulti
/// logical coords are scaled across the virtual screen.
pub fn pen_sample_from_event(
    pe: &PenEvent,
    coords: &AffineTransform,
    vscreen: (i32, i32, u32, u32),
) -> PenSample {
    let (x, y) = coords.map_to_pixel(pe.x_norm, pe.y_norm);
    let (x_logical, y_logical) = coords.map_to_vmulti(pe.x_norm, pe.y_norm, vscreen);
    PenSample {
        x,
        y,
        x_logical,
        y_logical,
        pressure: pe.pressure,
        tilt_x_deg: round_tilt_deg(pe.tilt_x),
        tilt_y_deg: round_tilt_deg(pe.tilt_y),
        in_range: pe.in_range(),
        in_contact: pe.in_contact(),
        eraser: pe.is_eraser(),
        buttons: pe.buttons,
        captured_at: None,
    }
}

fn round_tilt_deg(deg: f32) -> i32 {
    if deg.is_finite() {
        deg.round().clamp(-90.0, 90.0) as i32
    } else {
        0
    }
}

/// Wire touch event → injector snapshot (only contacts currently down;
/// the injector derives Down/Up from the diff with the previous snapshot).
pub fn touch_points_from_event(te: &TouchEvent, coords: &AffineTransform) -> Vec<TouchPoint> {
    te.contacts
        .iter()
        .map(|c| {
            let (x, y) = coords.map_to_pixel(c.x_norm, c.y_norm);
            TouchPoint {
                id: c.pointer_id as u32,
                x,
                y,
                state: TouchState::Update,
            }
        })
        .collect()
}

/// Peek an initial setting from its `watch::Receiver` without marking it seen.
/// Uses the watch value only when the sender has published an unseen update;
/// otherwise preserves the explicit `fallback` from `SessionConfig`.
fn peek_initial_watch_value<T: Copy>(
    watch: Option<&tokio::sync::watch::Receiver<T>>,
    fallback: T,
) -> T {
    match watch {
        Some(rx) if rx.has_changed().unwrap_or(false) => *rx.borrow(),
        _ => fallback,
    }
}

/// Resolve an initial setting from its `watch::Receiver` and mark the current
/// watch value seen. Picks up any GUI update made while the session sat in
/// `Listening` or `HELLO_ANDROID`, while preserving an explicit `SessionConfig`
/// `fallback` when the watch sender never fired (e.g. in tests).
fn resolve_initial_watch_value<T: Clone>(
    watch: &mut Option<tokio::sync::watch::Receiver<T>>,
    fallback: T,
) -> T {
    match watch.as_mut() {
        Some(rx) if rx.has_changed().unwrap_or(false) => rx.borrow_and_update().clone(),
        Some(rx) => {
            let _ = rx.borrow_and_update();
            fallback
        }
        None => fallback,
    }
}

async fn wait_curve_change(
    rx: &mut Option<tokio::sync::watch::Receiver<penflow_core::inject::pressure::PressureCurve>>,
) -> penflow_core::inject::pressure::PressureCurve {
    if let Some(r) = rx.as_mut() {
        if r.changed().await.is_ok() {
            return *r.borrow_and_update();
        }
        // Sender dropped: disarm so future select! iterations stay parked.
        *rx = None;
    }
    std::future::pending().await
}

async fn wait_profile_change(
    rx: &mut Option<tokio::sync::watch::Receiver<penflow_core::inject::binding::PenButtonProfile>>,
) -> penflow_core::inject::binding::PenButtonProfile {
    if let Some(r) = rx.as_mut() {
        if r.changed().await.is_ok() {
            return r.borrow_and_update().clone();
        }
        // Sender dropped: disarm so future select! iterations stay parked.
        *rx = None;
    }
    std::future::pending().await
}

async fn wait_topology_change(
    rx: &mut Option<tokio::sync::watch::Receiver<SessionTopology>>,
) -> SessionTopology {
    if let Some(r) = rx.as_mut() {
        if r.changed().await.is_ok() {
            return *r.borrow_and_update();
        }
        *rx = None;
    }
    std::future::pending().await
}

async fn wait_disable_touch_change(rx: &mut Option<tokio::sync::watch::Receiver<bool>>) -> bool {
    if let Some(r) = rx.as_mut() {
        if r.changed().await.is_ok() {
            return *r.borrow_and_update();
        }
        *rx = None;
    }
    std::future::pending().await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadLoopExit {
    CleanGoodbye,
    AbruptEof,
}

async fn wait_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d.into()).await,
        None => std::future::pending().await,
    }
}

#[allow(clippy::too_many_arguments)]
async fn read_loop<R: AsyncRead + Unpin + Send + 'static>(
    mut reader: R,
    out: Outbound,
    input: InputHandle,
    mapping: tokio::sync::watch::Receiver<Mapping>,
    mut trace: Option<TraceWriter>,
    idr_tx: tokio::sync::mpsc::UnboundedSender<()>,
    session_start: Instant,
    mut disable_touch: bool,
    mut disable_touch_rx: Option<tokio::sync::watch::Receiver<bool>>,
    client_protocol: u8,
    mut pressure_curve: Option<
        tokio::sync::watch::Receiver<penflow_core::inject::pressure::PressureCurve>,
    >,
    mut pen_profile: Option<
        tokio::sync::watch::Receiver<penflow_core::inject::binding::PenButtonProfile>,
    >,
) -> Result<ReadLoopExit, SessionError> {
    // Frames are read on their own task: `read_frame` is not cancel-safe, so
    // it can't sit in a `select!` next to the leave-filter timer.
    let (frame_tx, mut frame_rx) = tokio::sync::mpsc::channel(256);
    // The tablet sends a time-sync request every second, so a silent
    // connection is a dead one.
    let reader_task = tokio::spawn(async move {
        loop {
            let r = match tokio::time::timeout(READ_IDLE_TIMEOUT, read_frame(&mut reader)).await {
                Ok(r) => r.map_err(SessionError::from),
                Err(_) => Err(SessionError::ReadIdle(READ_IDLE_TIMEOUT)),
            };
            let end = r.is_err();
            if frame_tx.send(r).await.is_err() || end {
                break;
            }
        }
    });
    let _reader_guard = AbortOnDrop(reader_task);

    let (mut pen_errors, mut touch_errors) = (ErrorLog::default(), ErrorLog::default());
    let mut leave_filter = LeaveFilter::new();
    let mut touch_may_be_down = false;
    // Clients from protocol 1 on send only real proximity exits; older
    // ones also send the HOVER_EXIT before every touch-down, which the
    // filter holds back. PENFLOW_DISABLE_LEAVE_FILTER=1 turns it off for
    // A/B runs.
    let filter_leaves = client_protocol < CLIENT_PROTOCOL_REAL_LEAVE
        && std::env::var("PENFLOW_DISABLE_LEAVE_FILTER").as_deref() != Ok("1");
    loop {
        // A new stream, or a rearranged desktop, can move or turn the target.
        let Mapping { target, vscreen } = *mapping.borrow();
        let coords = AffineTransform::from_normalized_to_rect(
            target.0, target.1, target.2, target.3, target.4,
        );
        let deadline = leave_filter.deadline();
        let next = tokio::select! {
            r = frame_rx.recv() => r,
            curve = wait_curve_change(&mut pressure_curve) => {
                input.set_curve(curve);
                continue;
            }
            profile = wait_profile_change(&mut pen_profile) => {
                input.set_profile(profile);
                continue;
            }
            disabled = wait_disable_touch_change(&mut disable_touch_rx) => {
                disable_touch = disabled;
                if disable_touch && touch_may_be_down {
                    input.push_touch(Vec::new(), &mut touch_errors);
                    touch_may_be_down = false;
                }
                continue;
            }
            _ = wait_deadline(deadline) =>
            {
                if let Some(leave) = leave_filter.flush() {
                    enqueue_pen_event(&input, &leave, &coords, vscreen, &mut pen_errors);
                }
                continue;
            }
        };
        let (msg_id, payload) = match next {
            Some(Ok(v)) => v,
            Some(Err(SessionError::Protocol(penflow_protocol::ProtocolError::Io(e))))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                return Ok(ReadLoopExit::AbruptEof);
            }
            Some(Err(e)) => {
                flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                return Err(e);
            }
            None => {
                flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                return Ok(ReadLoopExit::AbruptEof);
            }
        };

        if let Some(t) = trace.as_mut() {
            if let Err(e) = t.record(msg_id, &payload) {
                eprintln!("[read_loop] input trace write failed, stopping trace: {e}");
                trace = None;
            }
        }

        match msg_id {
            MSG_PEN_EVENT => {
                let pe = match PenEvent::decode(&payload) {
                    Ok(pe) => pe,
                    Err(e) => {
                        flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                        return Err(e.into());
                    }
                };
                if filter_leaves {
                    for ev in leave_filter.push(pe, Instant::now()) {
                        enqueue_pen_event(&input, &ev, &coords, vscreen, &mut pen_errors);
                    }
                } else {
                    enqueue_pen_event(&input, &pe, &coords, vscreen, &mut pen_errors);
                }
            }
            MSG_TOUCH_EVENT => {
                let te = match TouchEvent::decode(&payload) {
                    Ok(te) => te,
                    Err(e) => {
                        flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                        return Err(e.into());
                    }
                };
                if disable_touch {
                    // Release any fingers that were touching the tablet
                    // when the toggle flipped on; otherwise the OS would
                    // see them as stuck-pressed until the next session.
                    if touch_may_be_down {
                        input.push_touch(Vec::new(), &mut touch_errors);
                        touch_may_be_down = false;
                    }
                    continue;
                }
                let snapshot = touch_points_from_event(&te, &coords);
                touch_may_be_down = !snapshot.is_empty();
                input.push_touch(snapshot, &mut touch_errors);
            }
            MSG_TIME_SYNC_REQ => {
                let req = match TimeSyncReq::decode(&payload) {
                    Ok(req) => req,
                    Err(e) => {
                        flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                        return Err(e.into());
                    }
                };
                out.time_sync(req.android_t1_ns, session_start.elapsed().as_nanos() as i64);
            }
            MSG_REQUEST_IDR => {
                // Forward to run() which holds the engine.
                let _ = idr_tx.send(());
            }
            MSG_ANDROID_GOODBYE => {
                flush_leave(&mut leave_filter, &input, &coords, vscreen, &mut pen_errors);
                if !payload.is_empty() {
                    let reason = String::from_utf8_lossy(&payload).trim().to_string();
                    if !reason.is_empty() {
                        eprintln!("[read_loop] android sent fatal goodbye: {reason}");
                        return Err(SessionError::ClientFatal(reason));
                    }
                }
                eprintln!("[read_loop] android sent goodbye");
                return Ok(ReadLoopExit::CleanGoodbye);
            }
            other => {
                eprintln!(
                    "[read_loop] unhandled msg 0x{other:02x} len={}",
                    payload.len()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn codecs_follow_what_the_tablet_decodes() {
        use super::codec_order;
        use penflow_core::encoder::Codec::{Hevc, H264};
        assert_eq!(codec_order(Hevc, 0b11), [Hevc, H264]);
        assert_eq!(codec_order(H264, 0b11), [H264, Hevc]);
        assert_eq!(codec_order(Hevc, 0b01), [H264]);
        assert_eq!(codec_order(Hevc, 0b10), [Hevc]);
        assert_eq!(codec_order(Hevc, 0), [Hevc]);
    }

    use super::*;

    #[test]
    fn trims_native_and_scaled_modes_for_top_inset() {
        assert_eq!(
            adjust_resolution_for_top_inset(2200, 1440, 2200, 1440, 54, true),
            (2200, 1384)
        );
        assert_eq!(
            adjust_resolution_for_top_inset(2200, 1440, 2200, 1440, 54, false),
            (2200, 1386)
        );
        // 1650 * (1440 - 54) / 2200 = 1039 (integer floor of 1039.5).
        assert_eq!(
            adjust_resolution_for_top_inset(1650, 1080, 2200, 1440, 54, true),
            (1650, 1032)
        );
        assert_eq!(
            adjust_resolution_for_top_inset(1650, 1080, 2200, 1440, 54, false),
            (1650, 1038)
        );
        assert_eq!(
            adjust_resolution_for_top_inset(1920, 1080, 2200, 1440, 54, true),
            (1920, 1080)
        );
        assert_eq!(
            adjust_resolution_for_top_inset(1920, 1080, 2200, 1440, 54, false),
            (1920, 1080)
        );
        assert_eq!(
            adjust_resolution_for_top_inset(2200, 1440, 2200, 1440, 0, false),
            (2200, 1440)
        );
    }

    /// Moving the display (or the primary) moves only the target's corner
    /// and the virtual screen; size and rotation stay with the stream.
    #[test]
    fn a_moved_display_moves_only_the_corner() {
        let mut m = Mapping {
            target: (0, 0, 2880, 1800, 90),
            vscreen: (0, 0, 4800, 1800),
        };
        assert!(!m.rearrange((0, 0), (0, 0, 4800, 1800)));
        assert!(m.rearrange((-2880, 0), (-2880, 0, 4800, 1800)));
        assert_eq!(m.target, (-2880, 0, 2880, 1800, 90));
        assert_eq!(m.vscreen, (-2880, 0, 4800, 1800));
        // The primary moved, not this display: only the virtual screen changes.
        assert!(m.rearrange((-2880, 0), (-2880, -200, 4800, 2000)));
        assert_eq!(m.target, (-2880, 0, 2880, 1800, 90));
    }

    /// A restart loop ends: the fourth failure within a minute is final.
    #[test]
    fn restarts_are_limited_per_minute() {
        let mut r = Restarts::default();
        assert!((0..MAX_RESTARTS).all(|_| r.allow()));
        assert!(!r.allow());
        // Restarts older than the window no longer count.
        for t in r.0.iter_mut() {
            *t -= RESTART_WINDOW + Duration::from_secs(1);
        }
        assert!(r.allow());
    }

    #[test]
    fn restarts_reset_clears_budget() {
        let mut r = Restarts::default();
        assert!((0..MAX_RESTARTS).all(|_| r.allow()));
        assert!(!r.allow());
        r.reset();
        assert!(r.allow());
    }

    #[test]
    fn session_topology_round_trips_with_vdd() {
        assert_eq!(SessionTopology::Extend.to_vdd(), DesiredVddTopology::Extend);
        assert_eq!(
            SessionTopology::Duplicate.to_vdd(),
            DesiredVddTopology::Duplicate
        );
        assert_eq!(
            SessionTopology::PenOnly.to_vdd(),
            DesiredVddTopology::PenOnly
        );
        assert_eq!(
            SessionTopology::from_vdd(&VddTopology::Extended {
                gdi_device_name: r"\\.\DISPLAY40".into(),
            }),
            SessionTopology::Extend
        );
        assert_eq!(
            SessionTopology::from_vdd(&VddTopology::Cloned {
                source_gdi_device_name: r"\\.\DISPLAY1".into(),
            }),
            SessionTopology::Duplicate
        );
        assert_eq!(
            SessionTopology::from_vdd(&VddTopology::Disconnected),
            SessionTopology::PenOnly
        );
    }

    #[test]
    fn can_live_switch_respects_protocol_and_handshake_state() {
        use SessionTopology::{Duplicate, Extend, PenOnly};
        // Before the first HELLO_PC is sent, any topology change is always safe.
        assert!(can_live_switch(Extend, PenOnly, false, false, false));
        assert!(can_live_switch(Extend, Duplicate, false, false, false));
        // Protocol v1: neither stream restart nor live SCREEN_OFF.
        assert!(!can_live_switch(Extend, Duplicate, true, false, false));
        assert!(!can_live_switch(Extend, PenOnly, true, false, false));
        // Protocol v2: Extend <-> Duplicate live, PenOnly transitions reconnect.
        assert!(can_live_switch(Extend, Duplicate, true, true, false));
        assert!(!can_live_switch(Extend, PenOnly, true, true, false));
        assert!(!can_live_switch(PenOnly, Duplicate, true, true, false));
        // Protocol v3: all transitions live.
        assert!(can_live_switch(Extend, Duplicate, true, true, true));
        assert!(can_live_switch(Extend, PenOnly, true, true, true));
        assert!(can_live_switch(PenOnly, Extend, true, true, true));
    }

    #[test]
    fn pick_target_physical_monitor_prefers_target_then_primary_and_skips_virtual() {
        let mk = |name: &str, x: i32, y: i32, looks_virtual: bool| MonitorInfo {
            adapter_index: 0,
            adapter_luid: 1,
            adapter_name: "GPU".into(),
            adapter_vendor_id: 0x8086,
            adapter_device_id: 1,
            adapter_is_software: false,
            output_index_within_adapter: 0,
            device_name: name.into(),
            width: 1920,
            height: 1080,
            desktop_coords: (x, y, x + 1920, y + 1080),
            rotation: 1,
            attached_to_desktop: true,
            looks_virtual,
        };
        let fallback = mk(r"\\.\DISPLAY9", 0, 0, false);
        let mons = vec![
            mk(r"\\.\DISPLAY40", 3840, 0, true),
            mk(r"\\.\DISPLAY2", 1920, 0, false),
            mk(r"\\.\DISPLAY1", 0, 0, false),
        ];
        assert_eq!(
            pick_target_physical_monitor(&mons, Some(r"\\.\display2"), &fallback).device_name,
            r"\\.\DISPLAY2"
        );
        assert_eq!(
            pick_target_physical_monitor(&mons, None, &fallback).device_name,
            r"\\.\DISPLAY1"
        );
        assert_eq!(
            pick_target_physical_monitor(&mons, Some(r"\\.\DISPLAY40"), &fallback).device_name,
            r"\\.\DISPLAY1"
        );
    }

    #[test]
    fn pick_target_physical_monitor_preserves_synthetic_but_not_stub_fallback() {
        let real = MonitorInfo {
            adapter_index: 0,
            adapter_luid: 1,
            adapter_name: "GPU".into(),
            adapter_vendor_id: 0x10DE,
            adapter_device_id: 1,
            adapter_is_software: false,
            output_index_within_adapter: 0,
            device_name: r"\\.\DISPLAY1".into(),
            width: 2560,
            height: 1440,
            desktop_coords: (0, 0, 2560, 1440),
            rotation: 1,
            attached_to_desktop: true,
            looks_virtual: false,
        };
        let synthetic = MonitorInfo {
            adapter_index: 0,
            adapter_luid: 0,
            adapter_name: "penflow-sim".into(),
            adapter_vendor_id: 0,
            adapter_device_id: 0,
            adapter_is_software: true,
            output_index_within_adapter: 0,
            device_name: r"\\.\PENFLOW-SIM".into(),
            width: 1600,
            height: 900,
            desktop_coords: (100, 200, 1700, 1100),
            rotation: 1,
            attached_to_desktop: false,
            looks_virtual: true,
        };
        let stub = SessionConfig::default().monitor;

        assert!(is_synthetic_monitor(&synthetic));
        assert!(!is_synthetic_monitor(&stub));
        assert!(!is_synthetic_monitor(&real));

        let picked_syn =
            pick_target_physical_monitor(std::slice::from_ref(&real), None, &synthetic);
        assert_eq!(picked_syn.device_name, r"\\.\PENFLOW-SIM");
        assert_eq!(picked_syn.desktop_coords, (100, 200, 1700, 1100));

        // Explicit target still overrides synthetic fallback.
        let picked_explicit = pick_target_physical_monitor(
            std::slice::from_ref(&real),
            Some(r"\\.\DISPLAY1"),
            &synthetic,
        );
        assert_eq!(picked_explicit.device_name, r"\\.\DISPLAY1");

        // Empty stub fallback must still resolve to the real primary monitor.
        let picked_stub = pick_target_physical_monitor(&[real], None, &stub);
        assert_eq!(picked_stub.device_name, r"\\.\DISPLAY1");
    }

    struct MockVdd {
        disabled: bool,
        events: Arc<StdMutex<Vec<&'static str>>>,
        cancel_on_disable: Option<Arc<AtomicBool>>,
    }

    impl VddLifecycle for MockVdd {
        fn friendly_name(&self) -> &str {
            "Mock Virtual Display"
        }

        fn instance_id(&self) -> &str {
            r"ROOT\DISPLAY\0000"
        }

        fn is_disabled(&self) -> Result<bool, VddError> {
            self.events.lock().unwrap().push("is_disabled");
            Ok(self.disabled)
        }

        fn disable(&mut self) -> Result<(), VddError> {
            self.events.lock().unwrap().push("disable");
            self.disabled = true;
            if let Some(flag) = &self.cancel_on_disable {
                flag.store(true, Ordering::Release);
            }
            Ok(())
        }

        fn enable(&mut self) -> Result<(), VddError> {
            self.events.lock().unwrap().push("enable");
            self.disabled = false;
            Ok(())
        }
    }

    #[test]
    fn prepare_and_enable_vdd_disables_stale_vdd_before_rewriting_xml() {
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mut vdd = MockVdd {
            disabled: false,
            events: events.clone(),
            cancel_on_disable: None,
        };
        let cancel = AtomicBool::new(false);
        let events_prepare = events.clone();
        let prepare = Some(VddSettingsWriter(Arc::new(move |w, h| {
            assert_eq!((w, h), (2880, 1800));
            events_prepare.lock().unwrap().push("prepare");
            Ok(())
        })));
        let events_snap = events.clone();
        let res =
            prepare_and_enable_vdd(&mut vdd, &cancel, prepare, Some((2880, 1800)), move || {
                events_snap.lock().unwrap().push("snapshot");
                Ok(vec![r"\\.\DISPLAY1".into()])
            });
        assert_eq!(res.unwrap().unwrap(), vec![r"\\.\DISPLAY1".to_string()]);
        assert_eq!(
            *events.lock().unwrap(),
            vec!["is_disabled", "disable", "prepare", "snapshot", "enable"]
        );
    }

    #[test]
    fn prepare_and_enable_vdd_skips_disable_when_already_disabled() {
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mut vdd = MockVdd {
            disabled: true,
            events: events.clone(),
            cancel_on_disable: None,
        };
        let cancel = AtomicBool::new(false);
        let events_prepare = events.clone();
        let prepare = Some(VddSettingsWriter(Arc::new(move |_, _| {
            events_prepare.lock().unwrap().push("prepare");
            Ok(())
        })));
        let events_snap = events.clone();
        let res =
            prepare_and_enable_vdd(&mut vdd, &cancel, prepare, Some((1920, 1200)), move || {
                events_snap.lock().unwrap().push("snapshot");
                Ok(Vec::new())
            });
        assert!(res.unwrap().is_ok());
        assert_eq!(
            *events.lock().unwrap(),
            vec!["is_disabled", "prepare", "snapshot", "enable"]
        );
    }

    #[test]
    fn prepare_and_enable_vdd_aborts_before_enable_when_prepare_fails() {
        let events = Arc::new(StdMutex::new(Vec::new()));
        let mut vdd = MockVdd {
            disabled: false,
            events: events.clone(),
            cancel_on_disable: None,
        };
        let cancel = AtomicBool::new(false);
        let events_prepare = events.clone();
        let prepare = Some(VddSettingsWriter(Arc::new(move |_, _| {
            events_prepare.lock().unwrap().push("prepare");
            Err("disk full".into())
        })));
        let events_snap = events.clone();
        let res =
            prepare_and_enable_vdd(&mut vdd, &cancel, prepare, Some((2880, 1800)), move || {
                events_snap.lock().unwrap().push("snapshot");
                Ok(Vec::new())
            });
        assert!(matches!(res, Some(Err(SessionError::Io(_)))));
        assert!(
            vdd.disabled,
            "stale VDD should remain disabled on XML error"
        );
        assert_eq!(
            *events.lock().unwrap(),
            vec!["is_disabled", "disable", "prepare"]
        );
    }

    #[test]
    fn prepare_and_enable_vdd_stops_after_disable_if_cancelled() {
        let events = Arc::new(StdMutex::new(Vec::new()));
        let cancel = Arc::new(AtomicBool::new(false));
        let mut vdd = MockVdd {
            disabled: false,
            events: events.clone(),
            cancel_on_disable: Some(cancel.clone()),
        };
        let events_prepare = events.clone();
        let prepare = Some(VddSettingsWriter(Arc::new(move |_, _| {
            events_prepare.lock().unwrap().push("prepare");
            Ok(())
        })));
        let events_snap = events.clone();
        let res =
            prepare_and_enable_vdd(&mut vdd, &cancel, prepare, Some((2880, 1800)), move || {
                events_snap.lock().unwrap().push("snapshot");
                Ok(Vec::new())
            });
        assert!(res.is_none());
        assert!(vdd.disabled);
        assert_eq!(*events.lock().unwrap(), vec!["is_disabled", "disable"]);
    }

    /// A closed packet queue (engine stopped or died) must end the video
    /// pump promptly; it used to spin on empty pops forever, so a dead
    /// capture thread looked like a frozen but "connected" session.
    #[tokio::test]
    async fn frame_pump_exits_when_queue_closes() {
        let queue = penflow_core::packet_queue::PacketQueue::<EncodedPacket>::new(4);
        let (out, _writer) = Outbound::spawn(Box::new(tokio::io::sink()), Instant::now());
        let (idr_tx, _idr_rx) = tokio::sync::mpsc::unbounded_channel();
        let pump = {
            let queue = queue.clone();
            tokio::task::spawn_blocking(move || {
                frame_pump(
                    queue,
                    out,
                    Arc::new(Stats::default()),
                    Arc::new(AtomicBool::new(false)),
                    idr_tx,
                    None,
                    Duration::from_millis(250),
                )
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        queue.close();
        tokio::time::timeout(Duration::from_secs(2), pump)
            .await
            .expect("frame_pump kept running after the queue closed")
            .unwrap();
    }

    fn packet(pts: i64, key: bool) -> EncodedPacket {
        EncodedPacket {
            bytes: vec![pts as u8; 4],
            pts_ns: pts,
            is_keyframe: key,
            encode_us: None,
        }
    }

    /// Frames the PTS values the pump wrote, in order.
    fn written_pts(buf: &[u8]) -> Vec<i64> {
        let mut out = Vec::new();
        let mut rest = buf;
        while rest.len() >= 5 {
            let len = u32::from_be_bytes(rest[1..5].try_into().unwrap()) as usize;
            let payload = &rest[5..5 + len];
            out.push(i64::from_be_bytes(payload[..8].try_into().unwrap()));
            rest = &rest[5 + len..];
        }
        out
    }

    /// When the queue overflows, the oldest frames are dropped. The frames
    /// after the gap reference frames the tablet never got, so sending them
    /// smears the picture until the next keyframe (up to the GOP length).
    /// The pump must skip them, ask for an IDR, and resume at the keyframe.
    #[tokio::test]
    async fn frame_pump_resyncs_on_a_keyframe_after_dropped_frames() {
        let queue = penflow_core::packet_queue::PacketQueue::<EncodedPacket>::new(2);
        // Capacity 2: pushing 1..=4 drops 1 (the keyframe) and 2.
        queue.push(packet(1, true));
        queue.push(packet(2, false));
        queue.push(packet(3, false));
        queue.push(packet(4, false));
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let (out, writer) = Outbound::spawn(Box::new(client), Instant::now());
        let (idr_tx, mut idr_rx) = tokio::sync::mpsc::unbounded_channel();
        let pump = {
            let queue = queue.clone();
            tokio::task::spawn_blocking(move || {
                frame_pump(
                    queue,
                    out,
                    Arc::new(Stats::default()),
                    Arc::new(AtomicBool::new(false)),
                    idr_tx,
                    None,
                    Duration::from_millis(250),
                )
            })
        };
        tokio::time::timeout(Duration::from_secs(2), idr_rx.recv())
            .await
            .expect("no IDR requested after frames were dropped")
            .unwrap();
        queue.push(packet(5, true));
        queue.push(packet(6, false));
        tokio::time::sleep(Duration::from_millis(100)).await;
        queue.close();
        tokio::time::timeout(Duration::from_secs(2), pump)
            .await
            .unwrap()
            .unwrap();
        // The pump held the last handle: the writer ends once it drains.
        writer.await.unwrap();
        let mut buf = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut server, &mut buf)
            .await
            .unwrap();
        assert_eq!(written_pts(&buf), vec![5, 6]);
    }

    /// If the encoder's initial keyframe was evicted from the bounded queue
    /// before `wait_for_keyframe` began popping, it must ask for a fresh IDR
    /// and return it rather than discarding P-frames until the 5 s timeout.
    #[tokio::test]
    async fn wait_for_keyframe_requests_idr_when_initial_keyframe_was_evicted() {
        let queue = penflow_core::packet_queue::PacketQueue::<EncodedPacket>::new(2);
        // Capacity 2: pushing 1..=3 evicts 1 (the initial keyframe).
        queue.push(packet(1, true));
        queue.push(packet(2, false));
        queue.push(packet(3, false));
        let mut idr_requests = 0u32;
        let pkt = wait_for_keyframe(&queue, Duration::from_secs(2), || {
            idr_requests += 1;
            queue.push(packet(4, true));
        })
        .await
        .expect("should recover on forced IDR");
        assert!(pkt.is_keyframe);
        assert_eq!(pkt.pts_ns, 4);
        assert_eq!(idr_requests, 1);
    }

    /// A closed queue during startup must fail immediately instead of waiting
    /// out the full keyframe timeout.
    #[tokio::test]
    async fn wait_for_keyframe_exits_promptly_when_queue_closes() {
        let queue = penflow_core::packet_queue::PacketQueue::<EncodedPacket>::new(2);
        queue.close();
        let res = tokio::time::timeout(
            Duration::from_secs(1),
            wait_for_keyframe(&queue, Duration::from_secs(5), || {}),
        )
        .await
        .expect("wait_for_keyframe stalled after the queue closed");
        assert!(
            matches!(res, Err(SessionError::EngineStopped(_))),
            "expected EngineStopped when queue closes"
        );
    }

    #[test]
    fn initial_watch_value_prefers_unseen_update_and_preserves_cfg_when_unfired() {
        use SessionTopology::{Duplicate, Extend, PenOnly};

        // None falls back to cfg.
        let mut none_rx: Option<tokio::sync::watch::Receiver<SessionTopology>> = None;
        assert_eq!(peek_initial_watch_value(none_rx.as_ref(), PenOnly), PenOnly);
        assert_eq!(resolve_initial_watch_value(&mut none_rx, PenOnly), PenOnly);

        // Unfired watch preserves explicit cfg override and stays clean.
        let (tx, rx) = tokio::sync::watch::channel(Extend);
        let mut watch = Some(rx);
        assert_eq!(peek_initial_watch_value(watch.as_ref(), PenOnly), PenOnly);
        assert_eq!(resolve_initial_watch_value(&mut watch, PenOnly), PenOnly);
        assert!(matches!(watch.as_ref().unwrap().has_changed(), Ok(false)));

        // Live GUI update while Listening is picked up by peek without draining,
        // then consumed by resolve_initial_watch_value.
        tx.send(Duplicate).unwrap();
        assert_eq!(peek_initial_watch_value(watch.as_ref(), Extend), Duplicate);
        assert!(matches!(watch.as_ref().unwrap().has_changed(), Ok(true)));
        assert_eq!(resolve_initial_watch_value(&mut watch, Extend), Duplicate);
        assert!(matches!(watch.as_ref().unwrap().has_changed(), Ok(false)));

        // Dropped sender with no unseen update falls back cleanly.
        drop(tx);
        assert_eq!(peek_initial_watch_value(watch.as_ref(), PenOnly), PenOnly);
        assert_eq!(resolve_initial_watch_value(&mut watch, PenOnly), PenOnly);
    }
}
