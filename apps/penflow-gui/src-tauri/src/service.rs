//! Always-running background service.
//!
//! Sits in a loop:
//!
//! 1. Wait for the Android client to connect via the ADB reverse tunnel.
//! 2. Run one [`penflow_server::Session`] until the client disconnects
//!    or the session errors.
//! 3. Go back to step 1.
//!
//! User can trigger `stop` via the GUI to pause the loop (e.g. before
//! reconfiguring); `start` resumes it. Settings are re-read at the
//! start of every accept cycle so changes from the GUI take effect on
//! the next reconnect without needing a service restart.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, watch, Mutex};
use tokio::task::JoinHandle;

use penflow_core::inject::binding::{
    key_combo, key_from_name, Binding as CoreBinding, MacroStep as CoreMacroStep, MouseButtonKind,
    PenButtonProfile, TriggerMode as CoreTriggerMode, MAX_MACRO_DELAY_MS, MAX_MACRO_STEPS,
};
use penflow_core::inject::pressure::PressureCurve;
use penflow_core::Engine;
use penflow_server::{
    DuplicateEncodeCap, Session, SessionConfig, SessionError, SessionEvent, SessionTopology,
    VddController, VddSettingsWriter,
};
use penflow_transport::adb::AdbLocalAbstractTransport;
use penflow_transport::Transport;

use crate::retry::RetryPolicy;
use crate::settings::{
    self, write_installed_vdd_settings, MacroStepSetting, MouseButton as SettingsMouseButton,
    SharedSettings, TriggerMode as SettingsTriggerMode,
};

/// Lifecycle events emitted by the running [`Service`]. Forwarded to
/// the Tauri frontend as window events.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServiceState {
    /// Service is paused; no transport is open.
    Stopped,
    /// Bringing up the ADB daemon and the reverse tunnel. On a fresh
    /// install this can take 10–30s the first time — Windows Defender
    /// scans adb.exe and the daemon initializes its keyring. We
    /// surface this as its own state instead of jumping straight to
    /// `Listening` so the user can tell the difference between
    /// "ready to accept a tablet" and "still warming up".
    Preparing,
    /// Service is running and waiting for an Android client to connect.
    Listening,
    /// Transport accepted a connection; handshake in progress.
    Connecting { peer: String },
    /// Session live.
    Connected {
        peer: String,
        device_width: u16,
        device_height: u16,
        /// Where pen input goes: "VMulti" or "synthetic pen".
        pen: String,
    },
    /// Session ended cleanly; the loop is about to go back to listening.
    Disconnected,
    /// Recoverable error. The loop will retry after a short backoff.
    Error { message: String },
}

/// Public interface to the background service. Owned by Tauri's managed
/// state.
pub struct Service {
    /// Held for the whole of `start` and `stop`, so a start can't overlap a
    /// stop that is still tearing the previous loop down. Never taken by
    /// the loop itself.
    lifecycle: Mutex<()>,
    /// Task handles and the latest state. Only ever held briefly: the loop
    /// takes it to publish a state, the GUI to read one.
    inner: Mutex<Inner>,
    /// Broadcasts every state transition. Frontend subscribes; commands
    /// call `current()` for the latest snapshot.
    events: broadcast::Sender<ServiceState>,
    settings: SharedSettings,
    /// Live pressure-curve channel subscribed to by each session so curve
    /// drags and saves take effect immediately without reconnecting.
    pressure_curve_tx: watch::Sender<PressureCurve>,
    /// Live pen-profile channel subscribed to by each session so button
    /// bindings, macros, and tilt sensitivity update immediately.
    pen_profile_tx: watch::Sender<PenButtonProfile>,
    /// Live topology channel subscribed to by each session for mid-session
    /// Extend / Duplicate / PenOnly switches.
    topology_tx: watch::Sender<SessionTopology>,
    /// Live touch-blocking channel subscribed to by each session.
    disable_touch_tx: watch::Sender<bool>,
    /// Broadcasts settings updates initiated externally (e.g. Win+P / Windows
    /// Display Settings topology sync) so the Tauri webview stays in sync.
    settings_events: broadcast::Sender<settings::Settings>,
}

struct Inner {
    /// `Some` when running; `None` when stopped.
    task: Option<JoinHandle<()>>,
    /// Sender used to ask the running task to exit.
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    /// Latest emitted state. Cached so newly-subscribed clients can be
    /// caught up immediately.
    last_state: ServiceState,
}

impl Service {
    pub fn new(settings: SharedSettings) -> Self {
        let (tx, _) = broadcast::channel(16);
        let (settings_events, _) = broadcast::channel(16);
        let (initial_curve, initial_profile, initial_topo, initial_disable_touch) = {
            let s = settings.read().expect("settings poisoned");
            (
                s.pressure_curve.to_core(),
                build_pen_profile(&s),
                to_session_topology(s.topology),
                s.disable_touch,
            )
        };
        let (pressure_curve_tx, _) = watch::channel(initial_curve);
        let (pen_profile_tx, _) = watch::channel(initial_profile);
        let (topology_tx, _) = watch::channel(initial_topo);
        let (disable_touch_tx, _) = watch::channel(initial_disable_touch);
        Self {
            lifecycle: Mutex::new(()),
            inner: Mutex::new(Inner {
                task: None,
                cancel: None,
                last_state: ServiceState::Stopped,
            }),
            events: tx,
            settings,
            pressure_curve_tx,
            pen_profile_tx,
            topology_tx,
            disable_touch_tx,
            settings_events,
        }
    }

    /// Push a new pressure curve to any active session immediately.
    pub fn update_pressure_curve(&self, curve: PressureCurve) {
        let _ = self.pressure_curve_tx.send(curve);
    }

    /// Push updated pen-button bindings and tilt sensitivity to any active
    /// session immediately.
    pub fn update_pen_profile(&self, profile: PenButtonProfile) {
        let _ = self.pen_profile_tx.send(profile);
    }

    /// Push a new display topology to any active session immediately.
    pub fn update_topology(&self, mode: settings::TopologyMode) {
        let next = to_session_topology(mode);
        self.topology_tx.send_if_modified(|cur| {
            if *cur != next {
                *cur = next;
                true
            } else {
                false
            }
        });
    }

    /// Push an updated `disable_touch` toggle to any active session immediately.
    pub fn update_disable_touch(&self, disabled: bool) {
        let _ = self.disable_touch_tx.send(disabled);
    }

    /// Subscribe to settings snapshots updated by external Windows CCD sync.
    pub fn subscribe_settings(&self) -> broadcast::Receiver<settings::Settings> {
        self.settings_events.subscribe()
    }

    /// Subscribe to state-transition events. Each subscriber gets every
    /// new state; lagging subscribers see the channel reset.
    pub fn subscribe(&self) -> broadcast::Receiver<ServiceState> {
        self.events.subscribe()
    }

    pub async fn current_state(&self) -> ServiceState {
        self.inner.lock().await.last_state.clone()
    }

    /// Start the accept-loop if not already running.
    pub async fn start(self: &Arc<Self>) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().await;
        self.start_locked().await
    }

    async fn start_locked(self: &Arc<Self>) -> Result<(), String> {
        let mut inner = self.inner.lock().await;
        // A loop that ended on its own (a panic) doesn't block a restart.
        if inner.task.as_ref().is_some_and(|t| !t.is_finished()) {
            if inner.cancel.is_none() {
                // A previous `stop()` cancelled/aborted the task, but it has not
                // finished unwinding yet; refuse to spawn a duplicate loop.
                drop(inner);
                let msg = "previous session is still stopping; please wait a moment and try again"
                    .to_string();
                eprintln!("[service] start refused: {msg}");
                self.emit(ServiceState::Error {
                    message: msg.clone(),
                })
                .await;
                return Err(msg);
            }
            return Ok(());
        }
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let me = Arc::clone(self);
        let task = tokio::spawn(async move {
            me.run_accept_loop(cancel_rx).await;
        });
        inner.task = Some(task);
        inner.cancel = Some(cancel_tx);
        Ok(())
    }

    /// Stop the accept-loop. Cancels any in-flight session as well.
    ///
    /// The state lock is not held while waiting for the loop: the loop
    /// takes it to publish every state change, so waiting under it made
    /// the loop block in `emit` and every stop wait the full timeout, with
    /// the GUI's status queries stuck behind it.
    pub async fn stop(&self) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().await;
        self.stop_locked().await
    }

    async fn stop_locked(&self) -> Result<(), String> {
        let (cancel, task) = {
            let mut inner = self.inner.lock().await;
            (inner.cancel.take(), inner.task.take())
        };
        if let Some(c) = cancel {
            let _ = c.send(());
        }
        if let Some(mut t) = task {
            // Give the loop time to finish naturally — `VddController`'s
            // Drop spawns the helper-shutdown sequence (5 s wait for the
            // helper to acknowledge stop + actually run devcon disable),
            // and `transport.shutdown` adds another 2 s. 10 s leaves
            // some slack so the persistent `devcon disable` writes
            // before the process exits (issue #22 — short timeout would
            // race the cleanup and leak VDD enabled).
            if tokio::time::timeout(Duration::from_secs(10), &mut t)
                .await
                .is_err()
            {
                eprintln!("[service] accept loop did not stop within 10 s; aborting");
                t.abort();
                if tokio::time::timeout(Duration::from_secs(2), &mut t)
                    .await
                    .is_err()
                {
                    // Retain the still-running JoinHandle (with `cancel = None`)
                    // so `start()` refuses to spawn a second concurrent loop.
                    self.inner.lock().await.task = Some(t);
                    let msg = "service stop timed out while previous session is still tearing down"
                        .to_string();
                    eprintln!("[service] {msg}");
                    self.emit(ServiceState::Error {
                        message: msg.clone(),
                    })
                    .await;
                    return Err(msg);
                }
            }
        }
        self.emit(ServiceState::Stopped).await;
        Ok(())
    }

    /// Atomically restart an idle `Listening` service while holding `lifecycle`
    /// across both stop and start so overlapping saves/reconnects cannot interleave.
    pub async fn restart_if_listening(self: &Arc<Self>) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().await;
        if !matches!(self.inner.lock().await.last_state, ServiceState::Listening) {
            return Ok(());
        }
        self.stop_locked().await?;
        self.start_locked().await
    }

    async fn emit(&self, s: ServiceState) {
        self.inner.lock().await.last_state = s.clone();
        let _ = self.events.send(s);
    }

    async fn run_accept_loop(self: Arc<Self>, mut cancel: tokio::sync::oneshot::Receiver<()>) {
        eprintln!("[service] accept loop started");
        let mut retry = RetryPolicy::default();
        const RAPID_DROP_THRESHOLD: Duration = Duration::from_secs(3);
        const RAPID_DROP_ERROR_COUNT: u32 = 2;
        let mut rapid_video_drops: u32 = 0;
        // One transport for as long as the service runs: the reverse tunnel
        // and its device watcher stay up between sessions. Opened again only
        // when accepting fails.
        let mut transport: Option<Arc<dyn Transport>> = None;
        let shut = |t: Option<Arc<dyn Transport>>| async move {
            if let Some(t) = t {
                let _ = tokio::time::timeout(Duration::from_secs(2), t.shutdown()).await;
            }
        };

        // Serialize Win+P topology saves on a single background task for the
        // lifetime of the accept loop (spawned here rather than in Service::new
        // so synchronous unit tests don't require a Tokio runtime). Keeps
        // event_pump non-blocking so a slow settings::save can never starve
        // ClientDroppedAbruptly past the drain timeout, while preserving FIFO
        // write order across sessions.
        //
        // The channel carries `()` rather than a cloned `Settings` snapshot so
        // each write re-reads the latest `me_for_saver.settings` under
        // `SAVE_FILE_LOCK` (via `settings::save_shared`), preventing a queued
        // Win+P save from reverting a concurrent GUI edit.
        let (settings_save_tx, mut settings_save_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let me_for_saver = Arc::clone(&self);
        let mut settings_saver = tokio::spawn(async move {
            while settings_save_rx.recv().await.is_some() {
                while settings_save_rx.try_recv().is_ok() {}
                let shared = Arc::clone(&me_for_saver.settings);
                let latest =
                    match tokio::task::spawn_blocking(move || settings::save_shared(&shared)).await
                    {
                        Ok(Ok(snapshot)) => snapshot,
                        Ok(Err(e)) => {
                            eprintln!("[service] failed to persist synced topology: {e}");
                            me_for_saver
                                .settings
                                .read()
                                .expect("settings poisoned")
                                .clone()
                        }
                        Err(e) => {
                            eprintln!("[service] synced topology save task failed: {e}");
                            me_for_saver
                                .settings
                                .read()
                                .expect("settings poisoned")
                                .clone()
                        }
                    };
                let _ = me_for_saver.settings_events.send(latest);
            }
        });

        loop {
            if cancel.try_recv().is_ok() {
                eprintln!("[service] cancel received, exiting");
                break;
            }

            let current = match &transport {
                Some(t) => Arc::clone(t),
                None => {
                    // Preparing until bind() is done (start-server + reverse
                    // can take a while on a fresh install), so Listening
                    // really means "ready for a tablet".
                    self.emit(ServiceState::Preparing).await;
                    let adb_path = bundled_or_path_adb();
                    eprintln!("[service] preparing — adb at '{adb_path}'");
                    match AdbLocalAbstractTransport::bind_with_adb("penflow", adb_path).await {
                        Ok(t) => {
                            eprintln!("[service] adb reverse OK; bound port={}", t.bound_port());
                            let t: Arc<dyn Transport> = Arc::new(t);
                            transport = Some(Arc::clone(&t));
                            t
                        }
                        Err(e) => {
                            let full = format!("adb reverse failed: {e}");
                            // The full text goes to the log file: the GUI
                            // badge truncates it.
                            eprintln!("[service] {full}");
                            // A missing adb is never fixed by retrying soon.
                            let missing_binary = e.kind() == std::io::ErrorKind::NotFound
                                || e.to_string().contains("Is adb on PATH?");
                            let backoff = if missing_binary {
                                Duration::from_secs(30)
                            } else {
                                Duration::from_secs(5)
                            };
                            self.emit(ServiceState::Error { message: full }).await;
                            tokio::select! {
                                _ = tokio::time::sleep(backoff) => continue,
                                _ = &mut cancel => break,
                            }
                        }
                    }
                }
            };
            self.emit(ServiceState::Listening).await;

            eprintln!("[service] building session config (VDD detect…)");
            let settings_for_cfg = Arc::clone(&self.settings);
            let pressure_curve_rx = self.pressure_curve_tx.subscribe();
            let pen_profile_rx = self.pen_profile_tx.subscribe();
            let topology_rx = self.topology_tx.subscribe();
            let disable_touch_rx = self.disable_touch_tx.subscribe();
            let cfg = match tokio::task::spawn_blocking(move || {
                build_session_config(
                    &settings_for_cfg,
                    pressure_curve_rx,
                    pen_profile_rx,
                    topology_rx,
                    disable_touch_rx,
                )
            })
            .await
            {
                Ok(cfg) => cfg,
                Err(e) => {
                    let msg = format!("session config task failed: {e}");
                    eprintln!("[service] {msg}");
                    self.emit(ServiceState::Error { message: msg }).await;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(5)) => continue,
                        _ = &mut cancel => break,
                    }
                }
            };
            if cancel.try_recv().is_ok() {
                eprintln!("[service] cancel received after config build, exiting");
                break;
            }
            eprintln!(
                "[service] session config: fallback={}x{}@{} codec={:?} vdd={}",
                cfg.monitor.width,
                cfg.monitor.height,
                cfg.fps,
                cfg.codec,
                cfg.vdd.is_some(),
            );

            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            let abrupt_drop: Arc<std::sync::Mutex<Option<(Duration, String)>>> =
                Arc::new(std::sync::Mutex::new(None));
            let abrupt_for_pump = Arc::clone(&abrupt_drop);
            let me = Arc::clone(&self);
            let save_tx = settings_save_tx.clone();
            let mut event_pump = tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    eprintln!("[service] session event: {ev:?}");
                    match ev {
                        SessionEvent::TopologyChanged(new_topo) => {
                            let new_mode = from_session_topology(new_topo);
                            let changed = {
                                let mut guard = me.settings.write().expect("settings poisoned");
                                if guard.topology == new_mode {
                                    false
                                } else {
                                    guard.topology = new_mode;
                                    true
                                }
                            };
                            if changed {
                                me.topology_tx.send_if_modified(|cur| {
                                    if *cur != new_topo {
                                        *cur = new_topo;
                                        true
                                    } else {
                                        false
                                    }
                                });
                                if let Err(e) = save_tx.send(()) {
                                    eprintln!(
                                        "[service] failed to queue synced topology save: {e}"
                                    );
                                }
                            }
                        }
                        SessionEvent::ClientDroppedAbruptly {
                            stream_age,
                            stream_summary,
                        } => {
                            *abrupt_for_pump.lock().unwrap() = Some((stream_age, stream_summary));
                        }
                        other => {
                            if let Some(st) = translate_event(other) {
                                me.emit(st).await;
                            }
                        }
                    }
                }
            });

            eprintln!("[service] running session (waiting for android client)");
            // Pause reaches the session as `finish`: it wraps up at any
            // stage and says goodbye to the tablet.
            let (session_finish_tx, session_finish_rx) = tokio::sync::oneshot::channel::<()>();
            let run_started = std::time::Instant::now();
            // Set when the session ends with an error; reported after the
            // retry pause is known.
            let mut failure: Option<String> = None;
            let mut session_task = tokio::spawn(async move {
                let session = Session::new(cfg);
                session
                    .run(current, Some(tx), Some(session_finish_rx))
                    .await
            });
            let session_result = tokio::select! {
                r = &mut session_task => Some(r),
                _ = &mut cancel => {
                    eprintln!("[service] cancel requested — signaling session to finish");
                    let _ = session_finish_tx.send(());
                    None
                }
            };
            let Some(session_join_result) = session_result else {
                // Bounded: the goodbye write and the engine / virtual
                // display teardown.
                match tokio::time::timeout(Duration::from_secs(7), &mut session_task).await {
                    Ok(_) => eprintln!("[service] session honored finish signal"),
                    Err(_) => {
                        eprintln!("[service] session finish timed out — aborting session task");
                        session_task.abort();
                    }
                }
                event_pump.abort();
                let _ = event_pump.await;
                break;
            };
            // Drain any trailing TopologyChanged / ClientDroppedAbruptly events
            // queued right before session.run returned.
            if tokio::time::timeout(Duration::from_millis(250), &mut event_pump)
                .await
                .is_err()
            {
                event_pump.abort();
                let _ = event_pump.await;
            }
            match session_join_result {
                Ok(Ok(())) => {
                    let drop_info = abrupt_drop.lock().unwrap().take();
                    match drop_info {
                        Some((age, summary)) if age < RAPID_DROP_THRESHOLD => {
                            rapid_video_drops += 1;
                            if rapid_video_drops >= RAPID_DROP_ERROR_COUNT {
                                let msg = format!(
                                    "tablet disconnected repeatedly after {:.1}s while streaming {summary} — Android hardware decoder likely rejected this resolution, FPS, or codec (try lowering resolution or switching codec)",
                                    age.as_secs_f32()
                                );
                                eprintln!("[service] {msg}");
                                failure = Some(msg);
                            } else {
                                eprintln!(
                                    "[service] rapid abrupt video drop ({:.1}s on {summary}); waiting for retry",
                                    age.as_secs_f32()
                                );
                                self.emit(ServiceState::Disconnected).await;
                            }
                        }
                        _ => {
                            rapid_video_drops = 0;
                            eprintln!("[service] session ended cleanly (Disconnected)");
                            self.emit(ServiceState::Disconnected).await;
                        }
                    }
                }
                Ok(Err(e)) => {
                    rapid_video_drops = 0;
                    if matches!(e, SessionError::Accept(_)) {
                        // Open the transport again next time.
                        shut(transport.take()).await;
                    }
                    let msg = format!("session: {e}");
                    eprintln!("[service] {msg}");
                    failure = Some(msg);
                }
                Err(e) => {
                    rapid_video_drops = 0;
                    let msg = format!("session task failed: {e}");
                    eprintln!("[service] {msg}");
                    failure = Some(msg);
                }
            }

            // Pause before accepting again; repeated failures back off
            // (see retry.rs). The error stays on screen for the whole
            // pause instead of being replaced by "Listening".
            let pause = retry.after_session(failure.is_some(), run_started.elapsed());
            if let Some(msg) = failure {
                let n = retry.consecutive_failures();
                let message = if n > 1 {
                    format!(
                        "{msg} (failed {n} times in a row; retrying in {} s)",
                        pause.as_secs()
                    )
                } else {
                    format!("{msg} (retrying in {} s)", pause.as_secs())
                };
                eprintln!("[service] {message}");
                self.emit(ServiceState::Error { message }).await;
            }
            tokio::select! {
                _ = tokio::time::sleep(pause) => {},
                _ = &mut cancel => break,
            }
        }

        // Flush any queued Win+P topology save concurrently with transport
        // shutdown so worst-case exit stays within Service::stop()'s 10 s cap
        // (7 s session finish + max(1 s flush, 2 s transport shutdown) = 9 s).
        drop(settings_save_tx);
        let flush_settings = async {
            if tokio::time::timeout(Duration::from_secs(1), &mut settings_saver)
                .await
                .is_err()
            {
                eprintln!("[service] timed out flushing synced topology save; aborting");
                settings_saver.abort();
            }
        };
        tokio::join!(flush_settings, shut(transport));
    }
}

fn to_session_topology(mode: settings::TopologyMode) -> SessionTopology {
    match mode {
        settings::TopologyMode::Extend => SessionTopology::Extend,
        settings::TopologyMode::Duplicate => SessionTopology::Duplicate,
        settings::TopologyMode::PenOnly => SessionTopology::PenOnly,
    }
}

fn from_session_topology(topo: SessionTopology) -> settings::TopologyMode {
    match topo {
        SessionTopology::Extend => settings::TopologyMode::Extend,
        SessionTopology::Duplicate => settings::TopologyMode::Duplicate,
        SessionTopology::PenOnly => settings::TopologyMode::PenOnly,
    }
}

fn translate_event(ev: SessionEvent) -> Option<ServiceState> {
    match ev {
        SessionEvent::Connecting { peer } => Some(ServiceState::Connecting { peer }),
        SessionEvent::Connected {
            peer,
            device_width,
            device_height,
            pen_backend,
        } => Some(ServiceState::Connected {
            peer,
            device_width,
            device_height,
            pen: pen_backend.to_string(),
        }),
        SessionEvent::Disconnected => Some(ServiceState::Disconnected),
        SessionEvent::Errored(e) => Some(ServiceState::Error { message: e }),
        SessionEvent::TopologyChanged(_) | SessionEvent::ClientDroppedAbruptly { .. } => None,
    }
}

/// Find the adb executable to use for this session.
///
/// Preference order:
///   1. **Bundled adb** at `<exe-dir>/adb/adb.exe`. The MSI installer
///      drops a private adb.exe + the two AdbWin*Api DLLs into the
///      Penflow install folder so the user doesn't need adb anywhere
///      on PATH. This is the reliable path that doesn't depend on
///      whatever the user's local Android tooling looks like.
///   2. **`adb` on PATH** as a fallback. Only hit when running against
///      `cargo tauri dev` from a checkout (where the bundled adb
///      isn't laid out next to the dev binary), or when the user
///      manually deleted Penflow's adb folder. The transport crate's
///      `resolve_through_shim` then handles scoop-style indirection
///      if applicable.
fn bundled_or_path_adb() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("adb").join("adb.exe");
            if bundled.is_file() {
                return bundled.to_string_lossy().into_owned();
            }
        }
    }
    "adb".to_string()
}

/// The monitor to capture when no virtual display is used: the primary
/// display (desktop origin at 0,0), not whichever attached output DXGI
/// happens to enumerate first. On a PC with two GPUs, or with the main
/// screen on the second output, the first one is often a side monitor,
/// and duplicate mode mirrored the wrong screen. Software adapters are
/// skipped; `exclude_virtual` also skips virtual displays (duplicate mode
/// must mirror a real screen). When `target_monitor` matches a usable
/// output (case-insensitively), it takes precedence over the primary.
fn pick_capture_monitor(
    monitors: &[penflow_core::monitors::MonitorInfo],
    target_monitor: Option<&str>,
    exclude_virtual: bool,
) -> Option<penflow_core::monitors::MonitorInfo> {
    let usable: Vec<&penflow_core::monitors::MonitorInfo> = monitors
        .iter()
        .filter(|m| {
            m.attached_to_desktop
                && !m.adapter_is_software
                && (!exclude_virtual || !m.looks_virtual)
        })
        .collect();
    if let Some(want) = target_monitor.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(m) = usable
            .iter()
            .find(|m| m.device_name.eq_ignore_ascii_case(want))
        {
            return Some((*m).clone());
        }
    }
    usable
        .iter()
        .find(|m| m.desktop_coords.0 == 0 && m.desktop_coords.1 == 0)
        .or_else(|| usable.first())
        .map(|m| (*m).clone())
}

fn build_session_config(
    settings: &SharedSettings,
    pressure_curve_watch: watch::Receiver<PressureCurve>,
    pen_profile_watch: watch::Receiver<PenButtonProfile>,
    topology_watch: watch::Receiver<SessionTopology>,
    disable_touch_watch: watch::Receiver<bool>,
) -> SessionConfig {
    let s = settings.read().expect("settings poisoned").clone();
    let monitors = Engine::list_monitors().unwrap_or_default();
    let attached = pick_capture_monitor(
        &monitors,
        s.target_monitor.as_deref(),
        !matches!(s.topology, settings::TopologyMode::Extend),
    )
    .or_else(|| monitors.first().cloned())
    .unwrap_or_else(stub_monitor);

    // Always keep the VDD controller available across all 3 modes so Win+P
    // and live Extend <-> Duplicate <-> PenOnly transitions work seamlessly.
    let vdd = VddController::detect().unwrap_or_else(|e| {
        eprintln!("[service] VDD detection failed: {e}");
        None
    });
    if vdd.is_none() {
        eprintln!(
            "[service] no virtual display installed: targeting physical monitor {}",
            attached.device_name
        );
    }
    let vdd_prepare_settings: Option<VddSettingsWriter> = vdd.as_ref().map(|_| {
        let base = s.clone();
        VddSettingsWriter(Arc::new(move |w: u32, h: u32| {
            let mut adjusted = base.clone();
            adjusted.vdd_resolution.width = w;
            adjusted.vdd_resolution.height = h;
            let resolved_gpu = settings::resolve_installed_vdd_gpu(adjusted.vdd_gpu.as_deref());
            write_installed_vdd_settings(&adjusted, resolved_gpu.as_deref())
                .map(|()| {
                    eprintln!(
                        "[service] VDD settings updated: {w}x{h} (gpu={})",
                        resolved_gpu.as_deref().unwrap_or("default")
                    );
                })
                .map_err(|e| e.to_string())
        }))
    });

    let vdd_target_resolution = vdd
        .as_ref()
        .map(|_| (s.vdd_resolution.width, s.vdd_resolution.height));

    let max_encode_size = match s.duplicate_resolution {
        settings::DuplicateResolution::MatchExtend => Some(DuplicateEncodeCap::Fixed(
            s.vdd_resolution.width,
            s.vdd_resolution.height,
        )),
        settings::DuplicateResolution::Native => Some(DuplicateEncodeCap::Native),
        settings::DuplicateResolution::Fixed { width, height } => {
            Some(DuplicateEncodeCap::Fixed(width, height))
        }
    };

    SessionConfig {
        monitor: attached,
        codec: s.codec.into(),
        bitrate_bps: s.bitrate_bps,
        fps: s.fps,
        idr_interval: None,
        motion_idr_threshold_bytes: None,
        motion_idr_min_interval: Duration::from_millis(250),
        vdd,
        vdd_target_resolution,
        vdd_prepare_settings,
        hud_enabled: s.hud_enabled,
        topology: to_session_topology(s.topology),
        max_encode_size,
        target_monitor_device: s.target_monitor.clone(),
        topology_watch: Some(topology_watch),
        disable_touch: s.disable_touch,
        disable_touch_watch: Some(disable_touch_watch),
        pen_profile: build_pen_profile(&s),
        pen_profile_watch: Some(pen_profile_watch),
        pressure_curve: s.pressure_curve.to_core(),
        pressure_curve_watch: Some(pressure_curve_watch),
        injector_factory: None,
        // Opt-in input recording for bug reports; see penflow-server::trace.
        input_trace: std::env::var_os("PENFLOW_INPUT_TRACE").map(Into::into),
    }
}

/// Convert the GUI's user-edited `settings::Settings` into the engine's
/// runtime `PenButtonProfile` (issue #6). The settings layer stores key
/// names as strings (`"Ctrl"`, `"E"`) for editor portability; the engine
/// wants `VIRTUAL_KEY` constants.
pub(crate) fn build_pen_profile(s: &settings::Settings) -> PenButtonProfile {
    PenButtonProfile {
        barrel_1: convert_binding(&s.bindings.button_0, &s.macros),
        barrel_2: convert_binding(&s.bindings.button_1, &s.macros),
        tertiary: convert_binding(&s.bindings.button_2, &s.macros),
        tip_threshold: 0.0,
        tilt_sensitivity: s.tilt_sensitivity.clamp(0.0, 2.5),
    }
}

fn convert_trigger_mode(mode: SettingsTriggerMode) -> CoreTriggerMode {
    match mode {
        SettingsTriggerMode::Tap => CoreTriggerMode::Tap,
        SettingsTriggerMode::Hold => CoreTriggerMode::Hold,
    }
}

fn convert_mouse_button(button: SettingsMouseButton) -> MouseButtonKind {
    match button {
        SettingsMouseButton::Left => MouseButtonKind::Left,
        SettingsMouseButton::Right => MouseButtonKind::Right,
        SettingsMouseButton::Middle => MouseButtonKind::Middle,
        SettingsMouseButton::X1 => MouseButtonKind::X1,
        SettingsMouseButton::X2 => MouseButtonKind::X2,
    }
}

fn resolve_key_tokens(
    keys: &[String],
) -> Vec<windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY> {
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        match key_combo(k) {
            Some(vks) if !vks.is_empty() => out.extend(vks),
            _ => {
                eprintln!("[bindings] unrecognised shortcut key token '{k}'; skipping");
            }
        }
    }
    out
}

fn resolve_step_keys(
    keys: &[String],
    legacy_key: Option<&str>,
) -> Vec<windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY> {
    if !keys.is_empty() {
        resolve_key_tokens(keys)
    } else if let Some(k) = legacy_key {
        key_combo(k)
            .filter(|v| !v.is_empty())
            .or_else(|| key_from_name(k).map(|vk| vec![vk]))
            .unwrap_or_default()
    } else {
        Vec::new()
    }
}

fn convert_macro_step(step: &MacroStepSetting) -> Vec<CoreMacroStep> {
    match step {
        MacroStepSetting::KeyTap { keys } => {
            let vks = resolve_key_tokens(keys);
            if vks.is_empty() {
                Vec::new()
            } else {
                vec![CoreMacroStep::KeyTap(vks)]
            }
        }
        MacroStepSetting::KeyDown { keys, key } => resolve_step_keys(keys, key.as_deref())
            .into_iter()
            .map(CoreMacroStep::KeyDown)
            .collect(),
        MacroStepSetting::KeyUp { keys, key } => resolve_step_keys(keys, key.as_deref())
            .into_iter()
            .rev()
            .map(CoreMacroStep::KeyUp)
            .collect(),
        MacroStepSetting::MouseTap { button } => {
            vec![CoreMacroStep::MouseTap(convert_mouse_button(*button))]
        }
        MacroStepSetting::MouseDown { button } => {
            vec![CoreMacroStep::MouseDown(convert_mouse_button(*button))]
        }
        MacroStepSetting::MouseUp { button } => {
            vec![CoreMacroStep::MouseUp(convert_mouse_button(*button))]
        }
        MacroStepSetting::DelayMs { ms } => {
            vec![CoreMacroStep::DelayMs((*ms).min(MAX_MACRO_DELAY_MS))]
        }
    }
}

fn convert_binding(b: &settings::Binding, macros: &[settings::MacroDefinition]) -> CoreBinding {
    match b {
        settings::Binding::None => CoreBinding::None,
        settings::Binding::Eraser => CoreBinding::Eraser,
        settings::Binding::Barrel => CoreBinding::Barrel,
        settings::Binding::Mouse { button, mode } => CoreBinding::Mouse {
            button: convert_mouse_button(*button),
            mode: convert_trigger_mode(*mode),
        },
        settings::Binding::Shortcut { keys, mode } => {
            let out = resolve_key_tokens(keys);
            if out.is_empty() {
                CoreBinding::None
            } else {
                CoreBinding::Shortcut {
                    keys: out,
                    mode: convert_trigger_mode(*mode),
                }
            }
        }
        settings::Binding::Macro { macro_id, steps } => {
            let resolved_steps: &[MacroStepSetting] = macro_id
                .as_deref()
                .and_then(|id| macros.iter().find(|m| m.id == id))
                .map(|m| m.steps.as_slice())
                .unwrap_or(steps.as_slice());
            let out: Vec<CoreMacroStep> = resolved_steps
                .iter()
                .take(MAX_MACRO_STEPS)
                .flat_map(convert_macro_step)
                .take(MAX_MACRO_STEPS)
                .collect();
            if out.is_empty() {
                CoreBinding::None
            } else {
                CoreBinding::Macro(out)
            }
        }
    }
}

fn stub_monitor() -> penflow_core::monitors::MonitorInfo {
    penflow_core::monitors::MonitorInfo {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VIRTUAL_KEY, VK_CONTROL, VK_E, VK_F1, VK_LWIN, VK_SHIFT,
    };

    fn mon(name: &str, x: i32, y: i32, virt: bool) -> penflow_core::monitors::MonitorInfo {
        penflow_core::monitors::MonitorInfo {
            device_name: name.into(),
            width: 1920,
            height: 1080,
            desktop_coords: (x, y, x + 1920, y + 1080),
            attached_to_desktop: true,
            looks_virtual: virt,
            ..stub_monitor()
        }
    }

    /// A loop that keeps publishing states (as the real one does while it
    /// shuts a session down) must not hold up `stop`, and status queries
    /// must answer meanwhile. Before the fix, stop waited out its whole
    /// 10 s timeout here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_does_not_wait_out_a_loop_that_publishes_states() {
        let svc = Arc::new(Service::new(Arc::new(std::sync::RwLock::new(
            settings::Settings::default(),
        ))));
        let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel();
        let me = Arc::clone(&svc);
        let task = tokio::spawn(async move {
            loop {
                me.emit(ServiceState::Listening).await;
                if cancel_rx.try_recv().is_ok() {
                    me.emit(ServiceState::Disconnected).await;
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        });
        {
            let mut inner = svc.inner.lock().await;
            inner.task = Some(task);
            inner.cancel = Some(cancel_tx);
        }
        let started = std::time::Instant::now();
        svc.stop().await.expect("stop should succeed");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stop took {:?}",
            started.elapsed()
        );
        assert!(matches!(svc.current_state().await, ServiceState::Stopped));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn start_refuses_duplicate_loop_while_previous_task_is_tearing_down() {
        let svc = Arc::new(Service::new(Arc::new(std::sync::RwLock::new(
            settings::Settings::default(),
        ))));
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let wedged = tokio::spawn(async move {
            let _ = release_rx.await;
        });
        {
            let mut inner = svc.inner.lock().await;
            inner.task = Some(wedged);
            inner.cancel = None;
        }
        let err = svc
            .start()
            .await
            .expect_err("start must refuse while previous task is still tearing down");
        assert!(err.contains("still stopping"));
        assert!(matches!(
            svc.current_state().await,
            ServiceState::Error { .. }
        ));
        let _ = release_tx.send(());
        svc.stop().await.expect("stop should finish after release");
    }

    #[test]
    fn capture_prefers_the_primary_display_over_enumeration_order() {
        // DXGI lists the left side monitor first; the primary is second.
        let ms = [mon("side", -1920, 0, false), mon("main", 0, 0, false)];
        assert_eq!(
            pick_capture_monitor(&ms, None, true).unwrap().device_name,
            "main"
        );
        assert_eq!(
            pick_capture_monitor(&ms, None, false).unwrap().device_name,
            "main"
        );
    }

    #[test]
    fn duplicate_mode_skips_a_virtual_primary() {
        let ms = [mon("vdd", 0, 0, true), mon("real", 1920, 0, false)];
        assert_eq!(
            pick_capture_monitor(&ms, None, true).unwrap().device_name,
            "real"
        );
        assert_eq!(
            pick_capture_monitor(&ms, None, false).unwrap().device_name,
            "vdd"
        );
    }

    #[test]
    fn detached_or_software_outputs_are_never_picked() {
        let mut off = mon("off", 0, 0, false);
        off.attached_to_desktop = false;
        let mut sw = mon("basic", 0, 0, false);
        sw.adapter_is_software = true;
        assert!(pick_capture_monitor(&[off, sw], None, false).is_none());
    }

    #[test]
    fn pick_capture_monitor_prefers_target_case_insensitively_and_trims() {
        let ms = [
            mon("main", 0, 0, false),
            mon(r"\\.\DISPLAY2", 1920, 0, false),
        ];
        assert_eq!(
            pick_capture_monitor(&ms, Some(r"  \\.\display2  "), true)
                .unwrap()
                .device_name,
            r"\\.\DISPLAY2"
        );
    }

    #[test]
    fn pick_capture_monitor_falls_back_when_target_unavailable_or_virtual() {
        let mut off = mon("off", -1920, 0, false);
        off.attached_to_desktop = false;
        let ms = [
            off,
            mon("vdd", -3840, 0, true),
            mon("side", 1920, 0, false),
            mon("main", 0, 0, false),
        ];
        assert_eq!(
            pick_capture_monitor(&ms, Some("vdd"), true)
                .unwrap()
                .device_name,
            "main"
        );
        assert_eq!(
            pick_capture_monitor(&ms, Some("off"), true)
                .unwrap()
                .device_name,
            "main"
        );
        assert_eq!(
            pick_capture_monitor(&ms, Some("   "), true)
                .unwrap()
                .device_name,
            "main"
        );
        assert_eq!(
            pick_capture_monitor(&ms, Some("vdd"), false)
                .unwrap()
                .device_name,
            "vdd"
        );
    }

    #[test]
    fn pick_capture_monitor_falls_back_to_first_usable_without_primary() {
        let ms = [mon("left", -1920, 0, false), mon("right", 1920, 0, false)];
        assert_eq!(
            pick_capture_monitor(&ms, Some("missing"), true)
                .unwrap()
                .device_name,
            "left"
        );
    }

    #[test]
    fn topology_mode_round_trips_with_session_topology() {
        for mode in [
            settings::TopologyMode::Extend,
            settings::TopologyMode::Duplicate,
            settings::TopologyMode::PenOnly,
        ] {
            assert_eq!(from_session_topology(to_session_topology(mode)), mode);
        }
    }

    #[test]
    fn translate_event_ignores_internal_sync_and_drop_events() {
        assert!(
            translate_event(SessionEvent::TopologyChanged(SessionTopology::Duplicate)).is_none()
        );
        assert!(translate_event(SessionEvent::ClientDroppedAbruptly {
            stream_age: Duration::from_secs(1),
            stream_summary: "1920x1080@60 HEVC".into(),
        })
        .is_none());
        assert!(matches!(
            translate_event(SessionEvent::Disconnected),
            Some(ServiceState::Disconnected)
        ));
        assert!(matches!(
            translate_event(SessionEvent::Errored("boom".into())),
            Some(ServiceState::Error { message }) if message == "boom"
        ));
    }

    #[test]
    fn update_topology_and_disable_touch_broadcast_live() {
        let svc = Service::new(Arc::new(std::sync::RwLock::new(
            settings::Settings::default(),
        )));
        let topo_rx = svc.topology_tx.subscribe();
        let touch_rx = svc.disable_touch_tx.subscribe();
        assert_eq!(*topo_rx.borrow(), SessionTopology::Extend);
        assert!(!*touch_rx.borrow());

        svc.update_topology(settings::TopologyMode::PenOnly);
        svc.update_disable_touch(true);
        assert_eq!(*topo_rx.borrow(), SessionTopology::PenOnly);
        assert!(*touch_rx.borrow());
    }

    #[test]
    fn parses_letters_case_insensitively() {
        assert_eq!(key_from_name("E"), Some(VK_E));
        assert_eq!(key_from_name("e"), Some(VK_E));
    }

    #[test]
    fn parses_modifier_aliases() {
        assert_eq!(key_from_name("Ctrl"), Some(VK_CONTROL));
        assert_eq!(key_from_name("Control"), Some(VK_CONTROL));
        assert_eq!(key_from_name("Meta"), Some(VK_LWIN));
        assert_eq!(key_from_name("Win"), Some(VK_LWIN));
    }

    #[test]
    fn parses_function_keys_in_range() {
        assert_eq!(key_from_name("F1"), Some(VK_F1));
        assert_eq!(key_from_name("F24"), Some(VIRTUAL_KEY(0x87)));
        assert_eq!(key_from_name("F25"), None);
        assert_eq!(key_from_name("F0"), None);
    }

    #[test]
    fn parses_digit_keys() {
        assert_eq!(key_from_name("5"), Some(VIRTUAL_KEY(b'5' as u16)));
    }

    #[test]
    fn rejects_unknown_token() {
        assert_eq!(key_from_name("HyperUltra"), None);
    }

    #[test]
    fn key_combo_splits_on_plus() {
        let v = key_combo("Ctrl+Shift+E").unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], VK_CONTROL);
        assert_eq!(v[1], VK_SHIFT);
        assert_eq!(v[2], VK_E);
    }

    #[test]
    fn key_combo_returns_none_when_any_token_invalid() {
        assert!(key_combo("Ctrl+Nope").is_none());
    }

    #[test]
    fn convert_shortcut_hold_single_and_multi_key() {
        let b = settings::Binding::Shortcut {
            keys: vec!["Ctrl".into()],
            mode: SettingsTriggerMode::Hold,
        };
        match convert_binding(&b, &[]) {
            CoreBinding::Shortcut { keys, mode } => {
                assert_eq!(keys.as_slice(), &[VK_CONTROL]);
                assert_eq!(mode, CoreTriggerMode::Hold);
            }
            other => panic!("expected Shortcut(Hold, [VK_CONTROL]), got {other:?}"),
        }

        let b2 = settings::Binding::Shortcut {
            keys: vec!["Ctrl".into(), "Shift".into()],
            mode: SettingsTriggerMode::Hold,
        };
        match convert_binding(&b2, &[]) {
            CoreBinding::Shortcut { keys, mode } => {
                assert_eq!(keys.as_slice(), &[VK_CONTROL, VK_SHIFT]);
                assert_eq!(mode, CoreTriggerMode::Hold);
            }
            other => panic!("expected Shortcut(Hold, [VK_CONTROL, VK_SHIFT]), got {other:?}"),
        }
    }

    #[test]
    fn convert_shortcut_tap_with_combo_preserves_keys_and_mode() {
        let b = settings::Binding::Shortcut {
            keys: vec!["Ctrl".into(), "S".into()],
            mode: SettingsTriggerMode::Tap,
        };
        match convert_binding(&b, &[]) {
            CoreBinding::Shortcut { keys, mode } => {
                assert_eq!(keys.len(), 2);
                assert_eq!(keys[0], VK_CONTROL);
                assert_eq!(mode, CoreTriggerMode::Tap);
            }
            other => panic!("expected Shortcut(Tap), got {other:?}"),
        }
    }

    #[test]
    fn convert_mouse_passes_kind_and_mode() {
        let b = settings::Binding::Mouse {
            button: SettingsMouseButton::X1,
            mode: SettingsTriggerMode::Tap,
        };
        match convert_binding(&b, &[]) {
            CoreBinding::Mouse {
                button: MouseButtonKind::X1,
                mode: CoreTriggerMode::Tap,
            } => {}
            other => panic!("expected Mouse(X1, Tap), got {other:?}"),
        }
    }

    #[test]
    fn convert_macro_and_profile_tilt_sensitivity() {
        let s = settings::Settings {
            tilt_sensitivity: 1.8,
            macros: vec![settings::MacroDefinition {
                id: "m1".into(),
                name: "Quick Erase".into(),
                steps: vec![
                    MacroStepSetting::KeyTap {
                        keys: vec!["Ctrl".into(), "E".into()],
                    },
                    MacroStepSetting::DelayMs { ms: 20 },
                    MacroStepSetting::MouseTap {
                        button: SettingsMouseButton::X2,
                    },
                ],
            }],
            bindings: settings::PenBindings {
                button_0: settings::Binding::Macro {
                    macro_id: Some("m1".into()),
                    steps: Vec::new(),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let prof = build_pen_profile(&s);
        assert!((prof.tilt_sensitivity - 1.8).abs() < 1e-6);
        match prof.barrel_1 {
            CoreBinding::Macro(steps) => {
                assert_eq!(steps.len(), 3);
                assert_eq!(steps[0], CoreMacroStep::KeyTap(vec![VK_CONTROL, VK_E]));
                assert_eq!(steps[1], CoreMacroStep::DelayMs(20));
                assert_eq!(steps[2], CoreMacroStep::MouseTap(MouseButtonKind::X2));
            }
            other => panic!("expected Macro, got {other:?}"),
        }
    }

    #[test]
    fn convert_barrel_passes_native_barrel() {
        assert!(matches!(
            convert_binding(&settings::Binding::Barrel, &[]),
            CoreBinding::Barrel
        ));
    }

    #[test]
    fn convert_macro_shortcut_down_and_up_expand_chords() {
        let s = settings::Settings {
            macros: vec![settings::MacroDefinition {
                id: "m_chord".into(),
                name: "Hold chord".into(),
                steps: vec![
                    MacroStepSetting::KeyDown {
                        keys: vec!["Ctrl".into(), "Shift".into()],
                        key: None,
                    },
                    MacroStepSetting::KeyUp {
                        keys: vec!["Ctrl".into(), "Shift".into()],
                        key: None,
                    },
                ],
            }],
            bindings: settings::PenBindings {
                button_0: settings::Binding::Macro {
                    macro_id: Some("m_chord".into()),
                    steps: Vec::new(),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        match build_pen_profile(&s).barrel_1 {
            CoreBinding::Macro(steps) => {
                assert_eq!(
                    steps,
                    vec![
                        CoreMacroStep::KeyDown(VK_CONTROL),
                        CoreMacroStep::KeyDown(VK_SHIFT),
                        CoreMacroStep::KeyUp(VK_SHIFT),
                        CoreMacroStep::KeyUp(VK_CONTROL),
                    ]
                );
            }
            other => panic!("expected Macro, got {other:?}"),
        }
    }
}
