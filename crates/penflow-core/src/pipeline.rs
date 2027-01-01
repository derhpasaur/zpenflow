//! Capture + encode loop.
//!
//! Owns the D3D11 device, capturer, color converter, encoder session, and a
//! stable BGRA "keepalive" texture (HANDOFF §2.3 #2 + #6). Runs the hot path
//! on a dedicated thread; the server consumes encoded packets from the queue.
//!
//! Loop shape:
//!   1. Read the IDR-request flag (cleared atomically).
//!   2. `acquire_frame(timeout)` from DDA.
//!   3. If a real frame arrived (and the user desktop is shown), move it into
//!      the keepalive via `CopyResource` (same-size BGRA8) or `TonemapBlitter`
//!      (HDR / non-BGRA8 / downscaled), then composite the cursor sprite.
//!      If it timed out, the keepalive holds the last frame — reusing it
//!      keeps the encoder warm and avoids the 80 ms cold-start spike.
//!   4. `converter.convert(&keepalive)` writes the cached NV12 output.
//!   5. `encoder.submit_frame(converter.output_texture(), pts_ns, force_idr)`.
//!   6. Drain `encoder.try_packet()` into the packet queue.
//!
//! A single force-IDR request is consumed atomically per loop iteration —
//! repeated requests within one iteration coalesce to one IDR.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BOX};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, GetCurrentThread,
    SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

use crate::capture::dxgi::PointerPosition;
use crate::capture::Capturer;
use crate::color::{clear_bgra_texture_to_black, create_bgra_keepalive_texture, ColorConverter};
use crate::cursor_blit::CursorBlitter;
use crate::d3d11::D3d11Context;
use crate::encoder::{EncodeSession, EncodedPacket};
use crate::error::{EngineError, EngineResult};
use crate::packet_queue::PacketQueue;
use crate::tonemap_blit::TonemapBlitter;

/// RAII guard for an MMCSS task subscription. Holds the handle returned by
/// `AvSetMmThreadCharacteristicsW` and reverts on drop. While alive, the
/// owning thread runs in MMCSS's "Capture" task scheduling category — for
/// our pipeline thread that means a Medium category boost (priority 16-22)
/// and protection against starvation by lower-priority work.
struct MmcssGuard {
    handle: HANDLE,
}

impl MmcssGuard {
    /// Subscribe the calling thread to the "Capture" MMCSS task. Returns
    /// `None` if the call fails (e.g. MMCSS service disabled or the process
    /// lacks the right). Best-effort — failure leaves the thread at default
    /// priority.
    fn acquire_capture() -> Option<Self> {
        let mut task_index: u32 = 0;
        // SAFETY: `AvSetMmThreadCharacteristicsW` writes the task index out
        // through the pointer and returns INVALID_HANDLE_VALUE on failure
        // (we treat any error result as failure and skip).
        let handle = unsafe { AvSetMmThreadCharacteristicsW(w!("Capture"), &mut task_index).ok()? };
        Some(Self { handle })
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        // SAFETY: `handle` came from a successful `AvSetMmThreadCharacteristicsW`.
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.handle);
        }
    }
}

/// Tunables for the encoder loop. Defaults match the v1.0 reference rig.
#[derive(Clone, Copy, Debug)]
pub struct PipelineConfig {
    /// Encode / keepalive width (pixels).
    pub width: u32,
    /// Encode / keepalive height (pixels).
    pub height: u32,
    /// Active (visible desktop) width inside the keepalive (<= `width`).
    pub active_width: u32,
    /// Active (visible desktop) height inside the keepalive (<= `height`).
    pub active_height: u32,
    /// Expected captured frame width (pixels). May exceed `width` when downscaling.
    pub capture_width: u32,
    /// Expected captured frame height (pixels). May exceed `height` when downscaling.
    pub capture_height: u32,
    pub fps: u32,
    /// `acquire_frame` timeout. Shorter values increase CPU wakeups when the
    /// desktop is static; `Default` uses 16 ms to pace keepalive resubmissions
    /// near 60 fps (Sunshine uses 200 ms, HANDOFF §1.2).
    pub acquire_timeout: Duration,
    /// Packet queue capacity. Drop-oldest-on-overflow (see `PacketQueue`),
    /// so depth tunes how many frames of consumer stall can stack up before
    /// the producer starts shedding stale frames. Default 2 keeps p99
    /// recovery tight: a transient send stall of ~16 ms (one frame at 60 fps)
    /// sheds rather than queues, so when the wire un-stalls the consumer
    /// flushes only the freshest frame instead of catching up through 100+ ms
    /// of stale backlog.
    pub packet_queue_capacity: usize,
    /// Anchor `Instant` for the per-frame `pts_ns` stamp (`pts = (now -
    /// pts_epoch).as_nanos()`). The server's TimeSync replies stamp t2/t3
    /// against `session_start`; if the pipeline used its own
    /// `Instant::now()` here, the Android HUD's translated PTS would be
    /// off by however long VDD enable + engine init took (~2 s on a cold
    /// start), making `displayedNs - ptsInAndroidNs` read several seconds
    /// instead of the actual ~20 ms e2e. The session passes its own
    /// `session_start` so both clocks share an epoch.
    pub pts_epoch: Instant,
    /// "SDR content brightness" slider value, expressed as the scRGB
    /// multiplier Windows applies to SDR content on a Windows-HDR-on
    /// desktop. 1.0 = default / HDR off / unknown. Values > 1 are
    /// common (boosted SDR for OLED HDR setups). Used by the tonemap
    /// shader to renormalise scRGB before clamping. Queried from
    /// `DisplayConfigGetDeviceInfo(GET_SDR_WHITE_LEVEL)` in
    /// `Engine::start`.
    pub scrgb_sdr_scale: f32,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        let fps = 60;
        Self {
            width: 2560,
            height: 1440,
            active_width: 2560,
            active_height: 1440,
            capture_width: 2560,
            capture_height: 1440,
            fps,
            // One frame at `fps`, floored at 16 ms (~60 fps) so idle
            // keepalives never saturate the tablet's hardware decoder.
            acquire_timeout: crate::default_acquire_timeout(fps),
            packet_queue_capacity: 2,
            pts_epoch: Instant::now(),
            scrgb_sdr_scale: 1.0,
        }
    }
}

pub struct Pipeline {
    queue: Arc<PacketQueue<EncodedPacket>>,
    stop: Arc<AtomicBool>,
    idr_request: Arc<AtomicBool>,
    keepalive_uses: Arc<AtomicU64>,
    /// Packets encoded so far.
    packets: Arc<AtomicU64>,
    /// Why the capture/encode thread stopped on its own (it never stops on
    /// its own unless something failed). Set before the queue is closed.
    failure: Arc<std::sync::Mutex<Option<String>>>,
    handle: Option<JoinHandle<EngineResult<()>>>,
}

impl Pipeline {
    /// Spawn the capture+encode loop. Takes ownership of every COM resource
    /// (single-threaded ownership model — see Send impls in d3d11/capture/color/encoder).
    pub fn start(
        ctx: D3d11Context,
        capturer: Capturer,
        converter: ColorConverter,
        encoder: Box<dyn EncodeSession>,
        cfg: PipelineConfig,
    ) -> EngineResult<Self> {
        let queue = PacketQueue::new(cfg.packet_queue_capacity);
        let stop = Arc::new(AtomicBool::new(false));
        let idr_request = Arc::new(AtomicBool::new(false));
        let keepalive_uses = Arc::new(AtomicU64::new(0));
        let packets = Arc::new(AtomicU64::new(0));

        let keepalive = create_bgra_keepalive_texture(&ctx.device, cfg.width, cfg.height)?;
        // D3D11 does NOT guarantee zero-init for USAGE_DEFAULT textures. If
        // we encode the keepalive before any DDA frame has overwritten it
        // (which happens on a freshly-attached VDD extend monitor — its
        // desktop is blank, no content changes, DDA returns
        // WAIT_TIMEOUT forever), the encoder receives an undefined-state
        // texture and rejects with MF_E_UNSUPPORTED_D3D_TYPE
        // (0xC00D6D76, "the content is not supported for the current
        // Direct3D device"). Explicit black clear gives the encoder a
        // valid input no matter what.
        clear_bgra_texture_to_black(&ctx, &keepalive)?;

        // Cursor compositor: bound once to the keepalive's RTV. Failing to
        // build it shouldn't kill the session — fall back to a no-cursor
        // stream rather than refusing to start. The most likely failure is
        // D3DCompile / D3DCompiler_47.dll missing, which is rare on Win10+
        // but possible on hardened images.
        let cursor_blitter = match CursorBlitter::new(
            &ctx,
            &keepalive,
            cfg.capture_width,
            cfg.capture_height,
            cfg.active_width,
            cfg.active_height,
        ) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!(
                    "[pipeline] CursorBlitter::new failed ({:?}); cursor will not be visible \
                     in the stream. Set HardwareCursor=false in vdd_settings.xml as a fallback.",
                    e
                );
                None
            }
        };

        // Tonemap blitter: handles non-BGRA formats (HDR10 PQ, scRGB float,
        // RGBA8) AND any capture→encode downscale (including BGRA8). When the
        // DDA frame is already same-size BGRA8 we take the `CopyResource` fast
        // path and the blitter goes unused. Build it eagerly so we surface
        // shader-compile failures at session start rather than mid-stream when
        // HDR switches on — and fail fast here if downscaling is required.
        let cfg_needs_scale =
            (cfg.capture_width, cfg.capture_height) != (cfg.active_width, cfg.active_height);
        let tonemap_blitter = match TonemapBlitter::new(
            &ctx,
            &keepalive,
            cfg.active_width,
            cfg.active_height,
            cfg.width,
            cfg.height,
        ) {
            Ok(b) => {
                // Push the user's "SDR content brightness" slider value
                // into the shader cbuffer. Without this, scRGB inputs
                // get clamp-clipped at 1.0 and any SDR content the
                // user has boosted above 80 nits looks "blown out" on
                // the tablet — the visible "Windows UI is overexposed"
                // symptom. See `sdr_white_level.rs`.
                b.set_scrgb_sdr_scale(cfg.scrgb_sdr_scale);
                eprintln!(
                    "[pipeline] tonemap blitter ready; scRGB SDR scale = {:.3}",
                    cfg.scrgb_sdr_scale,
                );
                Some(b)
            }
            Err(e) => {
                if cfg_needs_scale {
                    eprintln!(
                        "[pipeline] TonemapBlitter::new failed ({:?}); cannot downscale \
                         {}x{} -> {}x{}.",
                        e, cfg.capture_width, cfg.capture_height, cfg.width, cfg.height
                    );
                    return Err(e);
                }
                eprintln!(
                    "[pipeline] TonemapBlitter::new failed ({:?}); HDR-display capture will \
                     show as black. Same-size SDR (BGRA) capture is unaffected.",
                    e
                );
                None
            }
        };

        let q = Arc::clone(&queue);
        let q_close = Arc::clone(&queue);
        let s = Arc::clone(&stop);
        let idr = Arc::clone(&idr_request);
        let ka = Arc::clone(&keepalive_uses);
        let pk = Arc::clone(&packets);
        let failure = Arc::new(std::sync::Mutex::new(None));
        let fail = Arc::clone(&failure);
        let handle = thread::Builder::new()
            .name("penflow-encode".into())
            .spawn(move || {
                // Subscribe to the MMCSS "Capture" scheduling category and
                // bump the thread to TIME_CRITICAL within it. The MMCSS
                // handle is RAII-dropped at thread exit; SetThreadPriority
                // is not reverted explicitly because the thread terminates
                // immediately afterwards.
                let _mmcss = MmcssGuard::acquire_capture();
                // SAFETY: GetCurrentThread returns a pseudo-handle valid
                // for the calling thread; SetThreadPriority on it is safe.
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                }

                let pts_epoch = cfg.pts_epoch;
                let mut state = LoopState {
                    ctx,
                    capturer,
                    converter,
                    encoder,
                    keepalive,
                    cursor_blitter,
                    tonemap_blitter,
                    last_pointer: None,
                    queue: q,
                    stop: s,
                    idr_request: idr,
                    keepalive_uses: ka,
                    packets: pk,
                    cfg,
                    has_real_frame: false,
                    start_instant: pts_epoch,
                    last_dda_format: None,
                    blanked: false,
                    trace: std::env::var_os("PENFLOW_PIPELINE_TRACE").is_some(),
                };
                // A panic must end the stream like an error does: record
                // it and close the queue, or the session waits on a
                // producer that is gone.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let r = state.run();
                    drop(state);
                    r
                }))
                .unwrap_or_else(|panic| Err(EngineError::Panicked(panic_message(&*panic))));
                // Whatever the reason, nothing will be pushed any more:
                // record why (if it failed) and close the queue so the
                // consumer wakes up instead of waiting on a dead producer.
                if let Err(e) = &result {
                    eprintln!("[pipeline] capture/encode thread stopped: {e}");
                    *fail.lock().unwrap() = Some(e.to_string());
                }
                q_close.close();
                result
            })
            .map_err(|_| EngineError::NotInitialized)?;

        Ok(Self {
            queue,
            stop,
            idr_request,
            keepalive_uses,
            packets,
            failure,
            handle: Some(handle),
        })
    }

    /// Wait until the first packet is encoded: the proof that this
    /// capture method, GPU and encoder work together.
    pub fn wait_first_packet(&self, timeout: Duration) -> EngineResult<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.packets.load(Ordering::Acquire) > 0 {
                return Ok(());
            }
            if let Some(why) = self.failure() {
                return Err(EngineError::PipelineStopped(why));
            }
            if self.handle.as_ref().map_or(true, |h| h.is_finished()) {
                return Err(EngineError::PipelineStopped(
                    "the capture/encode thread ended".into(),
                ));
            }
            if Instant::now() >= deadline {
                return Err(EngineError::NoFirstPacket(timeout));
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn packet_queue(&self) -> Arc<PacketQueue<EncodedPacket>> {
        Arc::clone(&self.queue)
    }

    /// Why the capture/encode thread stopped by itself, if it did.
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap().clone()
    }

    /// Request an IDR on the next encoded frame. Idempotent within a single
    /// iteration of the capture loop.
    pub fn request_idr(&self) {
        self.idr_request.store(true, Ordering::Release);
    }

    /// Total number of times the loop fell back to encoding the keepalive
    /// because DDA timed out while the user desktop was shown
    /// (HANDOFF §2.3 #2 prevention metric).
    pub fn keepalive_uses(&self) -> u64 {
        self.keepalive_uses.load(Ordering::Acquire)
    }

    /// Signal the loop to stop, drain in-flight work, and join the thread.
    pub fn stop(mut self) -> EngineResult<()> {
        self.stop.store(true, Ordering::Release);
        self.queue.close();
        if let Some(h) = self.handle.take() {
            match h.join() {
                Ok(r) => r,
                Err(_) => Err(EngineError::NotInitialized),
            }
        } else {
            Ok(())
        }
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.queue.close();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct LoopState {
    ctx: D3d11Context,
    capturer: Capturer,
    converter: ColorConverter,
    encoder: Box<dyn EncodeSession>,
    keepalive: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    /// `None` if compositor failed to build (see Pipeline::start). When
    /// `None`, cursor blits are silently skipped.
    cursor_blitter: Option<CursorBlitter>,
    /// Format-conversion, tonemap, and downscale shader, used when DDA
    /// returns non-BGRA frames (HDR10 PQ, scRGB float, RGBA8) or when
    /// `capture_size != encode_size`. `None` only if shader compile failed
    /// at startup without downscaling (in which case HDR captures will be
    /// black; same-size SDR BGRA captures still use `CopyResource`).
    tonemap_blitter: Option<TonemapBlitter>,
    /// Last pointer position seen from DDA. Persisted across frames because
    /// `AcquiredFrame::pointer_position()` returns `None` on frames where
    /// the cursor didn't move; we still need to draw it at the previous
    /// location since each copy/blit overwrites the keepalive.
    last_pointer: Option<PointerPosition>,
    queue: Arc<PacketQueue<EncodedPacket>>,
    stop: Arc<AtomicBool>,
    idr_request: Arc<AtomicBool>,
    keepalive_uses: Arc<AtomicU64>,
    packets: Arc<AtomicU64>,
    cfg: PipelineConfig,
    has_real_frame: bool,
    start_instant: Instant,
    /// Last DDA format we logged the routing decision for. Lets us emit
    /// one log line per format transition (HDR toggled, monitor swap)
    /// instead of every tick. `None` until the first frame.
    last_dda_format: Option<windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT>,
    /// The keepalive was cleared to black because the user's desktop is
    /// not on screen (PC locked, UAC prompt).
    blanked: bool,
    /// Cached `PENFLOW_PIPELINE_TRACE` flag, read once at `Pipeline::start`.
    trace: bool,
}

impl LoopState {
    fn run(&mut self) -> EngineResult<()> {
        while !self.stop.load(Ordering::Acquire) {
            self.tick()?;
        }
        Ok(())
    }

    fn tick(&mut self) -> EngineResult<()> {
        let force_idr = self.idr_request.swap(false, Ordering::AcqRel);
        let trace = self.trace;
        if trace {
            eprintln!(
                "[pipeline] tick: acquiring (timeout={:?})",
                self.cfg.acquire_timeout
            );
        }
        // While the PC is locked or a UAC prompt is up, stream black: what
        // the capturer still sees (the last frame, or with WGC the desktop
        // behind the lock screen) must not stay readable on the tablet.
        let desktop_shown = self.capturer.user_desktop_shown();
        let acquired = match self.capturer.acquire_frame(self.cfg.acquire_timeout) {
            Ok(v) => v.filter(|_| desktop_shown),
            Err(e) => {
                eprintln!("[pipeline] acquire_frame ERR: {e:?}");
                return Err(e);
            }
        };
        if !desktop_shown && !self.blanked {
            clear_bgra_texture_to_black(&self.ctx, &self.keepalive)?;
            self.blanked = true;
            self.last_pointer = None;
        } else if desktop_shown {
            self.blanked = false;
        }
        let now = Instant::now();

        match acquired {
            Some(mut frame) => {
                if trace {
                    eprintln!("[pipeline] got DDA frame, copying to keepalive");
                    eprintln!(
                        "[pipeline] {}",
                        describe_texture("captured_frame", frame.texture())
                    );
                    eprintln!(
                        "[pipeline] {}",
                        describe_texture("keepalive_before_copy", &self.keepalive)
                    );
                }

                // Move DDA pixels into the BGRA keepalive. Two paths:
                //
                //   - **Fast path**: when DDA returns same-size BGRA8 (the
                //     common unscaled SDR case, also always true for the
                //     bundled VDD), `CopyResource` is a pure GPU memcpy —
                //     ~150 µs at 4K on RTX 5070.
                //
                //   - **Tonemap path**: when DDA returns RGBA8 / HDR10
                //     PQ / scRGB float or when downscaling (`needs_scale`),
                //     run a pixel shader that does transfer-function decode
                //     + tonemap + sRGB encode (or passthrough linear sample
                //     for BGRA8 downscale). Required because `CopyResource`
                //     between mismatched formats or sizes silently no-ops.
                //
                // The tonemap blitter is `None` only if shader
                // compilation failed at session start on an unscaled
                // stream; scaled streams fail fast in `Pipeline::start`
                // (and guard against `None` here too).
                // CopyResource between textures of different sizes is a
                // silent no-op: the stream would freeze on the last frame
                // while looking connected. The capturer catches mode changes
                // on reinit; this catches any it can't see.
                let (fw, fh) = texture_size(frame.texture());
                if (fw, fh) != (self.cfg.capture_width, self.cfg.capture_height) {
                    return Err(crate::error::EngineError::DisplayChanged(format!(
                        "captured frames are {fw}x{fh}, expected {}x{}",
                        self.cfg.capture_width, self.cfg.capture_height
                    )));
                }
                let dda_format = texture_format(frame.texture());
                let needs_tonemap = !is_bgra8(dda_format);
                let needs_scale = (fw, fh) != (self.cfg.active_width, self.cfg.active_height);
                let needs_pad = (self.cfg.active_width, self.cfg.active_height)
                    != (self.cfg.width, self.cfg.height);
                if needs_tonemap || needs_scale {
                    if let Some(blitter) = self.tonemap_blitter.as_ref() {
                        log_format_change_once(
                            &mut self.last_dda_format,
                            dda_format,
                            needs_scale,
                            true,
                            (fw, fh),
                            (self.cfg.active_width, self.cfg.active_height),
                        );
                        if let Err(e) = blitter.convert(&self.ctx, frame.texture(), dda_format) {
                            if needs_scale {
                                eprintln!(
                                    "[pipeline] shader downscale {fw}x{fh} -> {}x{} failed: {e:?}",
                                    self.cfg.width, self.cfg.height
                                );
                                return Err(e);
                            }
                            eprintln!(
                                "[pipeline] tonemap convert ERR (fmt={}): {e:?} — \
                                 falling back to CopyResource (will be black)",
                                dda_format.0
                            );
                            if needs_pad {
                                copy_padded_bgra(
                                    &self.ctx,
                                    frame.texture(),
                                    &self.keepalive,
                                    self.cfg.active_width,
                                    self.cfg.active_height,
                                    self.cfg.width,
                                    self.cfg.height,
                                );
                            } else {
                                unsafe {
                                    self.ctx
                                        .immediate_context
                                        .CopyResource(&self.keepalive, frame.texture());
                                }
                            }
                        }
                    } else if needs_scale {
                        eprintln!(
                            "[pipeline] cannot downscale {fw}x{fh} -> {}x{} without TonemapBlitter",
                            self.cfg.width, self.cfg.height
                        );
                        return Err(crate::error::EngineError::NotInitialized);
                    } else {
                        // Tonemap blitter unavailable (shader compile
                        // failed at startup). Logging once is enough —
                        // every subsequent tick would otherwise spam.
                        log_format_change_once(
                            &mut self.last_dda_format,
                            dda_format,
                            false,
                            false,
                            (fw, fh),
                            (self.cfg.active_width, self.cfg.active_height),
                        );
                        if needs_pad {
                            copy_padded_bgra(
                                &self.ctx,
                                frame.texture(),
                                &self.keepalive,
                                self.cfg.active_width,
                                self.cfg.active_height,
                                self.cfg.width,
                                self.cfg.height,
                            );
                        } else {
                            unsafe {
                                self.ctx
                                    .immediate_context
                                    .CopyResource(&self.keepalive, frame.texture());
                            }
                        }
                    }
                } else {
                    // Same-size BGRA8 fast path. Record the current format so
                    // a future HDR-on toggle gets logged once when it occurs.
                    log_format_change_once(
                        &mut self.last_dda_format,
                        dda_format,
                        false,
                        self.tonemap_blitter.is_some(),
                        (fw, fh),
                        (self.cfg.active_width, self.cfg.active_height),
                    );
                    if needs_pad {
                        copy_padded_bgra(
                            &self.ctx,
                            frame.texture(),
                            &self.keepalive,
                            self.cfg.active_width,
                            self.cfg.active_height,
                            self.cfg.width,
                            self.cfg.height,
                        );
                    } else {
                        unsafe {
                            self.ctx
                                .immediate_context
                                .CopyResource(&self.keepalive, frame.texture());
                        }
                    }
                }
                self.has_real_frame = true;

                // Pull cursor state. Shape only ships when it changed — if
                // GetFramePointerShape errors we keep the cached one rather
                // than failing the whole tick (a missing cursor for one
                // frame is far cheaper than aborting the session).
                if let Some(blitter) = self.cursor_blitter.as_mut() {
                    match frame.take_shape_update() {
                        Ok(Some(shape)) => {
                            if let Err(e) = blitter.update_shape(&self.ctx, &shape) {
                                eprintln!("[pipeline] cursor update_shape err: {e:?}");
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            eprintln!("[pipeline] take_shape_update err: {e:?}");
                        }
                    }
                }
                if let Some(pos) = frame.pointer_position() {
                    self.last_pointer = Some(pos);
                }
                drop(frame);

                // Composite the cursor onto the freshly-written keepalive. The
                // copy/blit above wipes any cursor we drew last tick, so we
                // always re-blit. When `Visible=false` (cursor on a different
                // monitor) we skip — the keepalive then carries no cursor
                // until DDA tells us otherwise.
                if let (Some(blitter), Some(pos)) =
                    (self.cursor_blitter.as_ref(), self.last_pointer)
                {
                    if pos.visible {
                        if let Err(e) = blitter.composite(&self.ctx, pos.x, pos.y) {
                            eprintln!("[pipeline] cursor composite err: {e:?}");
                        }
                    }
                }
            }
            None => {
                // DDA timed out. Re-encode the keepalive texture. Two
                // sub-cases:
                //   - has_real_frame=true → keepalive holds the last
                //     captured DDA frame (HANDOFF §2.3 #2 cold-start
                //     protection).
                //   - has_real_frame=false → keepalive holds the explicit
                //     black clear from `Pipeline::start`. We still encode it
                //     so wait_for_keyframe sees an IDR; otherwise on a
                //     freshly-extended VDD output (where the desktop can be
                //     blank with no content changes, so DDA may not fire)
                //     wait_for_keyframe times out forever.
                // Don't count ticks intentionally blanked while the PC is
                // locked or a UAC prompt is up (no DDA timeout fallback).
                if desktop_shown {
                    self.keepalive_uses.fetch_add(1, Ordering::AcqRel);
                }
            }
        }

        // BGRA → NV12 (writes to the converter's stable output texture).
        if let Err(e) = self.converter.convert(&self.keepalive) {
            eprintln!("[pipeline] convert ERR: {e:?}");
            return Err(e);
        }
        if trace {
            eprintln!("[pipeline] convert ok, submitting frame to encoder");
            eprintln!(
                "[pipeline] {}",
                describe_texture("encoder_input", self.converter.output_texture())
            );
        }

        // Encode.
        let pts_ns = now.duration_since(self.start_instant).as_nanos() as i64;
        if let Err(e) =
            self.encoder
                .submit_frame(self.converter.output_texture(), pts_ns, force_idr)
        {
            eprintln!("[pipeline] submit_frame ERR: {e:?}");
            return Err(e);
        }
        if trace {
            eprintln!("[pipeline] submit_frame ok, polling for output packets");
        }
        loop {
            match self.encoder.try_packet() {
                Ok(Some(pkt)) => {
                    if trace {
                        eprintln!(
                            "[pipeline] pushing pkt: {} bytes, keyframe={}",
                            pkt.bytes.len(),
                            pkt.is_keyframe
                        );
                    }
                    self.queue.push(pkt);
                    let n = self.packets.fetch_add(1, Ordering::Release) + 1;
                    fault_panic_after(n);
                }
                Ok(None) => break,
                Err(e) => {
                    eprintln!("[pipeline] try_packet ERR: {e:?}");
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}

/// Test switch: `PENFLOW_FAULT_PANIC_AFTER=N` panics the encode thread
/// after its Nth packet, once per process, to exercise recovery.
fn fault_panic_after(packets: u64) {
    static FIRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static AFTER: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let after = *AFTER.get_or_init(|| {
        std::env::var("PENFLOW_FAULT_PANIC_AFTER")
            .ok()
            .and_then(|v| v.parse().ok())
    });
    if after.is_some_and(|n| packets >= n) && !FIRED.swap(true, Ordering::AcqRel) {
        panic!("PENFLOW_FAULT_PANIC_AFTER={packets}");
    }
}

/// The text of a caught panic, when it has one.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into())
}

fn describe_texture(
    label: &str,
    tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
) -> String {
    let mut desc = windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC::default();
    unsafe {
        tex.GetDesc(&mut desc);
    }
    format!(
        "{label}: {}x{} fmt={} bind=0x{:x} misc=0x{:x} usage={} cpu=0x{:x}",
        desc.Width,
        desc.Height,
        desc.Format.0,
        desc.BindFlags,
        desc.MiscFlags,
        desc.Usage.0,
        desc.CPUAccessFlags
    )
}

fn texture_size(tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D) -> (u32, u32) {
    let mut desc = windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC::default();
    unsafe { tex.GetDesc(&mut desc) };
    (desc.Width, desc.Height)
}

/// Copy a 1:1 SDR BGRA8 frame (`active_w × active_h`) into the top-left of a
/// mod-8 padded keepalive (`encode_w × encode_h`) and edge-clamp the right and
/// bottom strips using disjoint 1 px `CopySubresourceRegion` blits.
fn copy_padded_bgra(
    ctx: &D3d11Context,
    src: &ID3D11Texture2D,
    dst: &ID3D11Texture2D,
    active_w: u32,
    active_h: u32,
    encode_w: u32,
    encode_h: u32,
) {
    if active_w == 0 || active_h == 0 {
        return;
    }
    unsafe {
        let ic = &ctx.immediate_context;
        // 1. Active frame -> (0, 0).
        let active_box = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: active_w,
            bottom: active_h,
            back: 1,
        };
        ic.CopySubresourceRegion(dst, 0, 0, 0, 0, src, 0, Some(&active_box));
        // 2. Right padding: replicate last active column (src -> dst).
        if encode_w > active_w {
            let col_box = D3D11_BOX {
                left: active_w - 1,
                top: 0,
                front: 0,
                right: active_w,
                bottom: active_h,
                back: 1,
            };
            for x in active_w..encode_w {
                ic.CopySubresourceRegion(dst, 0, x, 0, 0, src, 0, Some(&col_box));
            }
        }
        // 3. Bottom padding: replicate last active row across full encode_w
        //    (dst -> dst with strictly disjoint boxes, which also fills the
        //    bottom-right corner).
        if encode_h > active_h {
            let row_box = D3D11_BOX {
                left: 0,
                top: active_h - 1,
                front: 0,
                right: encode_w,
                bottom: active_h,
                back: 1,
            };
            for y in active_h..encode_h {
                ic.CopySubresourceRegion(dst, 0, 0, y, 0, dst, 0, Some(&row_box));
            }
        }
    }
}

/// Read just the texture's DXGI format. Used by the pipeline tick to
/// route between the same-size BGRA `CopyResource` fast path and
/// `TonemapBlitter` (HDR / non-BGRA8 / downscaling).
fn texture_format(
    tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
) -> windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT {
    let mut desc = windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC::default();
    unsafe { tex.GetDesc(&mut desc) };
    desc.Format
}

/// Whether the DDA format alone is compatible with `CopyResource` (the caller
/// must also check that capture and encode sizes match).
/// D3D11 `CopyResource` requires identical source/destination formats,
/// so this is strictly `B8G8R8A8_UNORM`. RGBA8, R10G10B10A2, and
/// RGBA16F all go through the tonemap shader.
fn is_bgra8(fmt: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT) -> bool {
    fmt == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM
}

/// Log a single line when the DDA format changes from one tick to the
/// next. Routine ticks within the same format are silent — adapter
/// changes are infrequent (HDR toggle, monitor swap, fullscreen-HDR
/// game launch) and worth surfacing without `PENFLOW_PIPELINE_TRACE`.
fn log_format_change_once(
    last: &mut Option<windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT>,
    current: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    needs_scale: bool,
    blitter_available: bool,
    capture_size: (u32, u32),
    encode_size: (u32, u32),
) {
    if *last == Some(current) {
        return;
    }
    let prev_str = last
        .map(|f| format!("{}", f.0))
        .unwrap_or_else(|| "<initial>".into());
    let path = if !is_bgra8(current) && !blitter_available {
        "CopyResource fallback — TonemapBlitter unavailable (will be black)"
    } else if !is_bgra8(current) && needs_scale {
        "TonemapBlitter shader + downscale path"
    } else if needs_scale {
        "TonemapBlitter downscale path"
    } else if is_bgra8(current) {
        "CopyResource fast path"
    } else {
        "TonemapBlitter shader path"
    };
    if needs_scale {
        eprintln!(
            "[pipeline] DDA format {} → {} ({}, {}x{} → {}x{})",
            prev_str, current.0, path, capture_size.0, capture_size.1, encode_size.0, encode_size.1
        );
    } else {
        eprintln!(
            "[pipeline] DDA format {} → {} ({})",
            prev_str, current.0, path
        );
    }
    *last = Some(current);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::dxgi::is_unsupported_here;
    use crate::color::ColorConverter;
    use crate::d3d11::D3d11Context;
    use crate::encoder::{mf::MfBackend, Codec, EncoderBackend, PixelFormat, SessionConfig};
    use crate::monitors;
    use crate::route::{CaptureMethod, Facts};

    /// End-to-end: spin the pipeline against the desktop for a few hundred ms,
    /// expect at least a couple of packets and at least one keyframe.
    #[test]
    #[ignore = "requires real D3D11 + NVENC pipeline; GitHub windows-latest VM has no GPU"]
    fn pipeline_emits_packets_and_keyframe() {
        let _g = crate::test_lock::lock_dda();
        let factory = crate::d3d11::create_dxgi_factory().expect("factory");
        let mons = monitors::enumerate(&factory).expect("monitors");
        let mon = mons
            .iter()
            .find(|m| m.attached_to_desktop && !m.adapter_is_software)
            .expect("attached output")
            .clone();
        let ctx = if crate::d3d11::selected_test_gpu(&factory).is_some() {
            D3d11Context::create_for_test()
        } else {
            let adapter = mon.open_adapter(&factory).expect("adapter");
            D3d11Context::create_on_adapter(adapter).expect("d3d11")
        };
        let setup_key = Facts::gather(&factory, &mon).setup_key();
        // Same device for capture and encode, exactly like `Engine::start`.
        // Only try DDA when `ctx` matches the adapter DXGI lists the monitor
        // under, and fall back to WGC if Optimus refuses DuplicateOutput
        // (`DXGI_ERROR_UNSUPPORTED`).
        let capturer = if ctx.adapter_luid == mon.adapter_luid {
            match Capturer::open(&ctx, mon.clone(), CaptureMethod::Dda, setup_key.clone()) {
                Ok(cap) => cap,
                Err(e) if is_unsupported_here(&e) => {
                    eprintln!(
                        "[pipeline-test] DDA unsupported on \"{}\" ({e}); falling back to WGC",
                        ctx.adapter_name
                    );
                    Capturer::open(&ctx, mon, CaptureMethod::Wgc, setup_key).expect("wgc capturer")
                }
                Err(e) => panic!("capturer: {e}"),
            }
        } else {
            eprintln!(
                "[pipeline-test] test GPU (0x{:016x}) != monitor adapter (0x{:016x}); using WGC",
                ctx.adapter_luid, mon.adapter_luid
            );
            Capturer::open(&ctx, mon, CaptureMethod::Wgc, setup_key).expect("wgc capturer")
        };
        // Sized by the captured frames, like `Engine::start`. (This used to
        // crop to 1920x1080, which only "worked" because copying a frame of
        // another size silently did nothing; the pipeline now rejects it.)
        let mode = capturer.frame_mode();
        let (width, height) = (mode.width, mode.height);
        let cfg = PipelineConfig {
            width,
            height,
            active_width: width,
            active_height: height,
            capture_width: width,
            capture_height: height,
            fps: 60,
            acquire_timeout: Duration::from_millis(50),
            packet_queue_capacity: 16,
            pts_epoch: Instant::now(),
            scrgb_sdr_scale: 1.0,
        };
        let conv = ColorConverter::new(&ctx, cfg.width, cfg.height, cfg.fps).expect("conv");
        // Share the same D3D11 context with the encoder (matching `Engine::start`).
        let backend = MfBackend::new().expect("MfBackend");
        let session_cfg = SessionConfig {
            width: cfg.width,
            height: cfg.height,
            fps: cfg.fps,
            bitrate_bps: 5_000_000,
            codec: Codec::Hevc,
            input_format: PixelFormat::Nv12,
        };
        let encoder = backend.make_session(&ctx, session_cfg).expect("session");

        let pipeline = Pipeline::start(ctx, capturer, conv, encoder, cfg).expect("start");
        // Force an IDR very early so we don't depend on the encoder's natural
        // GOP cadence.
        pipeline.request_idr();
        let q = pipeline.packet_queue();
        let mut got_keyframe = false;
        let mut packets = 0usize;
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            if let Some(pkt) = q.pop_timeout(Duration::from_millis(100)) {
                packets += 1;
                if pkt.is_keyframe {
                    got_keyframe = true;
                }
                if packets >= 5 && got_keyframe {
                    break;
                }
            }
        }
        let _ = pipeline.stop();
        assert!(packets >= 1, "pipeline produced zero packets in 800ms");
        assert!(got_keyframe, "no keyframe seen even after request_idr");
    }
}
