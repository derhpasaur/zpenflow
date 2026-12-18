//! Unified pen + touch injection via Win32 synthetic pointer devices.
//!
//! Replaces the earlier `Windows.UI.Input.Preview.Injection.InputInjector`
//! WinRT wrapper. The downstream effect is identical — Windows kernel
//! routes synthetic pointer events to Windows Ink-aware apps the same way
//! whether they originated from the WinRT wrapper or from a direct
//! `InjectSyntheticPointerInput` call. We moved off WinRT because that
//! layer was opaque about how it interpreted `PixelLocation` in 3+ monitor
//! topologies (issue #3 reproducer: VDD's pen offset proportional to a
//! third monitor's position in the virtual desktop).
//!
//! Coordinate-space note (issue #16): MSDN documents
//! `POINTER_INFO.ptPixelLocation` as virtual-desktop pixels — primary
//! monitor's top-left = (0, 0), with negative coords allowed for monitors
//! above/left of primary. The kernel synthetic-pointer router does NOT
//! follow this convention: it treats `ptPixelLocation` as offset from the
//! **virtual-screen bounding box** (i.e., from
//! `(SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN)`). When the topology has any
//! monitor extending above or left of primary, the two spaces differ by
//! exactly that origin, and pen strokes land the same delta away from the
//! pen tip (issue #16: 4K monitor taller than primary → primary's `top` is
//! negative in DXGI coords → injected coords land ~3 cm above the physical
//! touch on the VDD). We translate primary-relative → bbox-relative inside
//! `virtual_screen_origin()`.
//!
//! Wave-2 packaging note carried forward: `CreateSyntheticPointerDevice` is
//! a documented user32 export with no `inputInjectionBrokered` capability
//! requirement (that was a WinRT-side restriction). It works in unpackaged
//! and packaged Win32 processes alike, as long as the process is not under
//! a Service-context isolation that strips access to the active console
//! session's input subsystem.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{SetLastError, NO_ERROR, POINT};
use windows::Win32::UI::Controls::{
    CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
    POINTER_FEEDBACK_DEFAULT, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC_EX,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY,
};
use windows::Win32::UI::Input::Pointer::{
    InjectSyntheticPointerInput, POINTER_FLAGS, POINTER_INFO, POINTER_PEN_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE, PEN_MASK_TILT_X, PEN_MASK_TILT_Y,
    PT_PEN, PT_TOUCH, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    TOUCH_MASK_NONE,
};

use crate::error::{EngineError, EngineResult};

use super::binding::{
    MacroStep, MouseButtonKind, PenButtonProfile, MAX_MACRO_DELAY_MS, MAX_MACRO_STEPS,
};
use super::model::{
    InputModel, InputSink, OsAction, PenBackendKind, SyntheticPenFrame, TouchFrame,
};
use super::pressure::PressureCurve;
use super::vmulti::VMultiPen;
use super::{PenSample, TouchPoint};

/// Multi-touch device capacity: the kernel caps practical injection at
/// MAX_TOUCH_COUNT=10, plenty for the MovinkPad's 10-finger panel.
const MAX_TOUCH_CONTACTS: u32 = super::model::MAX_TOUCH_CONTACTS as u32;

/// Cap queued macros so rapid barrel-button taps on delayed macros cannot
/// build an unbounded backlog on the worker thread.
const MAX_QUEUED_MACROS: usize = 4;

/// Win32 `ERROR_ACCESS_DENIED` (5), returned when UIPI blocks `SendInput`.
const WIN32_ERROR_ACCESS_DENIED: u32 = 5;

/// Win32 `ERROR_DEVICE_NOT_CONNECTED` (1167), returned when VMulti is absent.
const WIN32_ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

/// Pen + touch injector: the pure [`InputModel`] decides what the OS should
/// see, an [`InputSink`] delivers it. Production uses [`Win32Sink`]; tests
/// and headless sessions use [`super::model::RecordingSink`] via
/// [`InputInjector::with_sink`].
pub struct InputInjector {
    model: InputModel,
    sink: Box<dyn InputSink>,
}

impl InputInjector {
    /// Build the production injector: Win32 synthetic pointer devices for
    /// pen (max 1) and touch (max 10), plus VMulti for the pen stream when
    /// the driver is installed. Sets `PER_MONITOR_AWARE_V2` process-wide so
    /// injected pixel coordinates are physical pixels, not DIPs.
    pub fn new() -> EngineResult<Self> {
        let sink = Win32Sink::new()?;
        let backend = if sink.vmulti.is_some() {
            PenBackendKind::VMulti
        } else {
            PenBackendKind::SyntheticPointer
        };
        Ok(Self::with_sink(backend, Box::new(sink)))
    }

    /// Injector over an arbitrary sink (tests, headless sessions, replay).
    pub fn with_sink(backend: PenBackendKind, sink: Box<dyn InputSink>) -> Self {
        Self {
            model: InputModel::new(backend),
            sink,
        }
    }

    /// The device pen samples go to.
    pub fn pen_backend(&self) -> PenBackendKind {
        self.model.backend()
    }

    /// Read-only view of the state machine (tests / diagnostics).
    pub fn model(&self) -> &InputModel {
        &self.model
    }

    /// Replace the active pen-button binding profile. Anything held by the
    /// previous profile is released first so it can't get stuck.
    pub fn set_pen_profile(&mut self, profile: PenButtonProfile) {
        let actions = self.model.set_pen_profile(profile);
        let _ = self.apply(&actions);
    }

    /// Replace the active pen pressure response curve. Takes effect on the
    /// next pen sample without touching button or pointer lifecycle state.
    pub fn set_pressure_curve(&mut self, curve: PressureCurve) {
        self.model.set_pressure_curve(curve);
    }

    /// Release held bindings when the pen leaves proximity. Enable only for
    /// clients whose `leave` is a real leave
    /// (`penflow_protocol::CLIENT_PROTOCOL_REAL_LEAVE`).
    pub fn set_release_bindings_on_leave(&mut self, on: bool) {
        self.model.set_release_on_leave(on);
    }

    /// Inject one pen sample (binding dispatch first, then the pen frame).
    pub fn inject_pen(&mut self, sample: &PenSample) -> EngineResult<()> {
        let before = self.model.pen_lifecycle();
        let actions = self.model.pen(sample);
        let (res, pointer_failed) = self.apply_tracked(&actions);
        if !pointer_failed {
            return res;
        }
        self.model.restore_pen_lifecycle(before);
        // The pen device went away for good (VMulti uninstalled or
        // disabled): carry on with the one that is left.
        match self.sink.pen_backend() {
            Some(now) if now != self.model.backend() => {
                eprintln!(
                    "[inject] {} is gone; pen input continues on the {now}",
                    self.model.backend()
                );
                self.model.set_backend(now);
                let actions = self.model.pen(sample);
                let (retry_res, retry_pointer_failed) = self.apply_tracked(&actions);
                // Roll back only if the fallback pointer frame itself failed; a non-pointer
                // error (e.g. UIPI-blocked SendInput) must not undo a delivered pen frame.
                if retry_pointer_failed {
                    self.model.restore_pen_lifecycle(before);
                }
                retry_res
            }
            _ => res,
        }
    }

    /// Inject a multi-touch snapshot (contacts currently down).
    pub fn inject_touch(&mut self, snapshot: &[TouchPoint]) -> EngineResult<()> {
        let before = self.model.touch_state();
        let actions = self.model.touch(snapshot);
        let (res, pointer_failed) = self.apply_tracked(&actions);
        if pointer_failed {
            self.model.restore_touch_state(before);
        }
        res
    }

    fn apply(&mut self, actions: &[OsAction]) -> EngineResult<()> {
        self.apply_tracked(actions).0
    }

    /// Apply a batch front to back. Every action is attempted even if an
    /// earlier one fails (a failed key-down must not swallow the pen frame
    /// that follows it). Returns the first error and whether a pointer
    /// frame (pen / touch / VMulti report) was among the failures.
    fn apply_tracked(&mut self, actions: &[OsAction]) -> (EngineResult<()>, bool) {
        let mut first_err = None;
        let mut pointer_failed = false;
        for a in actions {
            if let Err(e) = self.sink.apply(a) {
                pointer_failed |= matches!(
                    a,
                    OsAction::SyntheticPen(_)
                        | OsAction::SyntheticTouch(_)
                        | OsAction::VMultiPen(_)
                );
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        (
            match first_err {
                Some(e) => Err(e),
                None => Ok(()),
            },
            pointer_failed,
        )
    }
}

impl Drop for InputInjector {
    /// Session teardown for any reason (disconnect, pause, error): leave
    /// nothing held. Without this a barrel button held at disconnect kept
    /// Ctrl / the middle mouse button down system-wide (issue #49).
    fn drop(&mut self) {
        let actions = self.model.release_all();
        if let Err(e) = self.apply(&actions) {
            eprintln!("[inject] release on teardown failed: {e:?}");
        }
    }
}

/// Executes [`OsAction`]s against the live Windows input stack.
pub struct Win32Sink {
    /// `CreateSyntheticPointerDevice(PT_PEN, 1, …)`, created on first use:
    /// with VMulti it is never needed.
    pen_device: Option<HSYNTHETICPOINTERDEVICE>,
    /// `CreateSyntheticPointerDevice(PT_TOUCH, MAX_TOUCH_CONTACTS, …)`.
    touch_device: HSYNTHETICPOINTERDEVICE,
    /// VMulti virtual digitizer (issue #23). `None` when the driver is not
    /// installed; the model then emits synthetic-pointer pen frames.
    vmulti: Option<VMultiPen>,
}

// SAFETY: synthetic pointer device handles are usable from any thread once
// created; calls are serialised through the session's `Mutex<InputInjector>`.
unsafe impl Send for Win32Sink {}

impl Win32Sink {
    pub fn new() -> EngineResult<Self> {
        // Process-wide; idempotent. If the host already chose a different
        // DPI mode we inherit it; `Engine::start` enumerates monitors under
        // the same context so input/output spaces stay consistent.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

        let touch_device = unsafe {
            CreateSyntheticPointerDevice(PT_TOUCH, MAX_TOUCH_CONTACTS, POINTER_FEEDBACK_DEFAULT)
                .map_err(EngineError::from)?
        };

        // PENFLOW_DISABLE_VMULTI=1 forces the synthetic-pointer path even
        // when the driver is installed (testing the no-VMulti setup).
        let vmulti = match if std::env::var("PENFLOW_DISABLE_VMULTI").as_deref() == Ok("1") {
            Err(super::vmulti::VMultiError::NotFound)
        } else {
            VMultiPen::open()
        } {
            Ok(v) => {
                eprintln!("[inject] VMulti HID digitizer found — using VMulti path for pen");
                Some(v)
            }
            Err(e @ super::vmulti::VMultiError::Rejected(_)) => {
                eprintln!(
                    "[inject] VMulti probe: {e}. Another tablet driver (Huion / Gaomon) installed \
                     its own VMulti; Penflow's isn't running. Using InjectSyntheticPointerInput for pen"
                );
                None
            }
            Err(e) => {
                eprintln!(
                    "[inject] VMulti probe: {e}; falling back to InjectSyntheticPointerInput \
                     (install X9VoiD/vmulti-bin for higher-fidelity pen)"
                );
                None
            }
        };

        Ok(Self {
            pen_device: None,
            touch_device,
            vmulti,
        })
    }

    fn pen_device(&mut self) -> EngineResult<HSYNTHETICPOINTERDEVICE> {
        if let Some(d) = self.pen_device {
            return Ok(d);
        }
        let d = unsafe {
            CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT)
                .map_err(EngineError::from)?
        };
        self.pen_device = Some(d);
        Ok(d)
    }

    /// Write a VMulti report; on failure open the device again once (it
    /// comes back after a driver restart), else give it up.
    fn write_vmulti(&mut self, report: &super::vmulti::VMultiPenSample) -> EngineResult<()> {
        let Some(v) = self.vmulti.as_mut() else {
            // Gone: the injector moves to the synthetic pen.
            return Err(device_not_connected_error());
        };
        let Err(first) = v.write_pen(report) else {
            return Ok(());
        };
        let reopened = VMultiPen::open()
            .ok()
            .and_then(|mut v| v.write_pen(report).is_ok().then_some(v));
        match reopened {
            Some(v) => {
                eprintln!("[inject] VMulti write failed ({first}); reopened the device");
                self.vmulti = Some(v);
                Ok(())
            }
            None => {
                eprintln!(
                    "[inject] VMulti write failed ({first}) and the device can't be reopened"
                );
                self.vmulti = None;
                Err(match first {
                    crate::inject::vmulti::VMultiError::Win32(w)
                    | crate::inject::vmulti::VMultiError::Rejected(w) => EngineError::Win32(w),
                    crate::inject::vmulti::VMultiError::NotFound => device_not_connected_error(),
                })
            }
        }
    }
}

impl InputSink for Win32Sink {
    fn apply(&mut self, action: &OsAction) -> EngineResult<()> {
        match action {
            OsAction::Key { vk, down } => send_key_synced(InputSource::Pen, *vk, *down),
            OsAction::MouseMove { x, y } => send_mouse_move_to(*x, *y),
            OsAction::MouseButton { kind, down } => {
                send_mouse_button_synced(InputSource::Pen, *kind, *down)
            }
            OsAction::RunMacro(steps) => {
                enqueue_macro(steps);
                Ok(())
            }
            OsAction::SyntheticPen(frame) => inject_pen_frame(self.pen_device()?, frame),
            OsAction::SyntheticTouch(frames) => inject_touch_frames(self.touch_device, frames),
            OsAction::VMultiPen(report) => self.write_vmulti(report),
        }
    }

    fn pen_backend(&self) -> Option<PenBackendKind> {
        Some(if self.vmulti.is_some() {
            PenBackendKind::VMulti
        } else {
            PenBackendKind::SyntheticPointer
        })
    }
}

impl Drop for Win32Sink {
    fn drop(&mut self) {
        unsafe {
            DestroySyntheticPointerDevice(self.touch_device);
            if let Some(pen) = self.pen_device {
                DestroySyntheticPointerDevice(pen);
            }
        }
    }
}

fn device_not_connected_error() -> EngineError {
    EngineError::Win32(windows::core::Error::from(
        windows::core::HRESULT::from_win32(WIN32_ERROR_DEVICE_NOT_CONNECTED),
    ))
}

fn inject_pen_frame(device: HSYNTHETICPOINTERDEVICE, f: &SyntheticPenFrame) -> EngineResult<()> {
    let (vx, vy) = virtual_screen_origin();
    let pen_info = POINTER_PEN_INFO {
        pointerInfo: POINTER_INFO {
            pointerType: PT_PEN,
            pointerId: 1,
            pointerFlags: f.flags,
            ptPixelLocation: POINT {
                x: f.x - vx,
                y: f.y - vy,
            },
            ..Default::default()
        },
        penFlags: if f.inverted { PEN_FLAG_INVERTED } else { 0 },
        penMask: PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
        pressure: f.pressure,
        rotation: 0,
        tiltX: f.tilt_x,
        tiltY: f.tilt_y,
    };
    let infos = [POINTER_TYPE_INFO {
        r#type: PT_PEN,
        Anonymous: POINTER_TYPE_INFO_0 { penInfo: pen_info },
    }];
    unsafe { InjectSyntheticPointerInput(device, &infos).map_err(EngineError::from) }
}

fn inject_touch_frames(device: HSYNTHETICPOINTERDEVICE, frames: &[TouchFrame]) -> EngineResult<()> {
    if frames.is_empty() {
        return Ok(());
    }
    debug_assert!(frames.len() <= MAX_TOUCH_CONTACTS as usize);
    // Query once per snapshot so every contact shares the same virtual-screen
    // origin even across mid-session monitor arrangement changes.
    let (vx, vy) = virtual_screen_origin();
    let infos: Vec<POINTER_TYPE_INFO> = frames
        .iter()
        .map(|f| make_touch_info(f.id, f.x, f.y, f.flags, vx, vy))
        .collect();
    unsafe { InjectSyntheticPointerInput(device, &infos).map_err(EngineError::from) }
}

/// `(SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN)` — the top-left corner of the
/// virtual desktop's bounding rectangle. Equal to (0, 0) only when no
/// monitor extends above or left of the primary; otherwise negative in the
/// extended dimension.
///
/// We need this because of an undocumented coordinate-space mismatch on
/// `InjectSyntheticPointerInput`. The MSDN docs describe `ptPixelLocation`
/// as virtual-desktop pixels (primary-relative, with negatives allowed for
/// monitors that hang above or left of the primary) — same convention as
/// `IDXGIOutput::GetDesc().DesktopCoordinates`. In practice the kernel
/// pointer router treats `ptPixelLocation` as **bbox-relative** (offset
/// from `(SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN)`), so feeding raw DXGI
/// coords lands the synthetic pen exactly `(SM_XVIRTUALSCREEN,
/// SM_YVIRTUALSCREEN)` away from where it should be on any topology with a
/// non-zero virtual-screen origin (issue #16: VDD on the right of a 4K
/// taller than primary → 4K's `top` is negative → pen strokes appear ~3 cm
/// above the physical touch). Subtracting the origin here converts our
/// primary-relative coords to bbox-relative so the kernel routes events
/// onto the right monitor.
///
/// Re-queried per call rather than cached: cheap (~tens of ns), and
/// monitor topology changes (hot-plug, display-arrangement edit) move
/// `SM_*VIRTUALSCREEN` mid-session — caching would freeze the offset at
/// session start.
fn virtual_screen_origin() -> (i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        )
    }
}

fn virtual_screen_rect() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// Build a single touch contact's POINTER_TYPE_INFO. Contact rect is the
/// pixel itself (1×1) — we don't have geometric contact-area data from the
/// Android side, and apps that don't query rcContact are unaffected.
///
/// `(x, y)` arrives in primary-monitor-relative virtual-desktop pixels (DXGI
/// `DesktopCoordinates` space). We translate to virtual-screen-bbox-relative
/// pixels using `(vx, vy)` so the kernel pointer router lands events on the
/// correct monitor — see `virtual_screen_origin` for why.
fn make_touch_info(
    id: u32,
    x: i32,
    y: i32,
    flags: POINTER_FLAGS,
    vx: i32,
    vy: i32,
) -> POINTER_TYPE_INFO {
    let kx = x - vx;
    let ky = y - vy;
    let touch_info = POINTER_TOUCH_INFO {
        pointerInfo: POINTER_INFO {
            pointerType: PT_TOUCH,
            pointerId: id,
            pointerFlags: flags,
            ptPixelLocation: POINT { x: kx, y: ky },
            ..Default::default()
        },
        touchFlags: 0,
        touchMask: TOUCH_MASK_NONE,
        rcContact: windows::Win32::Foundation::RECT {
            left: kx,
            top: ky,
            right: kx + 1,
            bottom: ky + 1,
        },
        rcContactRaw: windows::Win32::Foundation::RECT {
            left: kx,
            top: ky,
            right: kx + 1,
            bottom: ky + 1,
        },
        orientation: 0,
        pressure: 0,
    };

    POINTER_TYPE_INFO {
        r#type: PT_TOUCH,
        Anonymous: POINTER_TYPE_INFO_0 {
            touchInfo: touch_info,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputSource {
    Pen,
    Macro,
}

/// Coordinates `SendInput` across the pen thread and the detached macro worker
/// so concurrent events never interleave and a macro's key/button release does
/// not yank away a modifier or button actively held by a pen binding.
#[derive(Default)]
struct InputSync {
    pen_keys: Vec<VIRTUAL_KEY>,
    macro_keys: Vec<VIRTUAL_KEY>,
    pen_buttons: Vec<MouseButtonKind>,
    macro_buttons: Vec<MouseButtonKind>,
}

impl InputSync {
    fn key_lists(&mut self, source: InputSource) -> (&mut Vec<VIRTUAL_KEY>, &Vec<VIRTUAL_KEY>) {
        match source {
            InputSource::Pen => (&mut self.pen_keys, &self.macro_keys),
            InputSource::Macro => (&mut self.macro_keys, &self.pen_keys),
        }
    }

    fn button_lists(
        &mut self,
        source: InputSource,
    ) -> (&mut Vec<MouseButtonKind>, &Vec<MouseButtonKind>) {
        match source {
            InputSource::Pen => (&mut self.pen_buttons, &self.macro_buttons),
            InputSource::Macro => (&mut self.macro_buttons, &self.pen_buttons),
        }
    }

    fn should_emit_key(&self, source: InputSource, vk: VIRTUAL_KEY, down: bool) -> bool {
        let (mine, other) = match source {
            InputSource::Pen => (&self.pen_keys, &self.macro_keys),
            InputSource::Macro => (&self.macro_keys, &self.pen_keys),
        };
        if down {
            !mine.contains(&vk) && !other.contains(&vk)
        } else {
            let mine_remaining = mine.iter().filter(|k| **k == vk).count().saturating_sub(1);
            mine_remaining == 0 && !other.contains(&vk)
        }
    }

    fn commit_key(&mut self, source: InputSource, vk: VIRTUAL_KEY, down: bool) {
        let (mine, _) = self.key_lists(source);
        if down {
            mine.push(vk);
        } else if let Some(pos) = mine.iter().rposition(|k| *k == vk) {
            mine.remove(pos);
        }
    }

    fn should_emit_button(&self, source: InputSource, kind: MouseButtonKind, down: bool) -> bool {
        let (mine, other) = match source {
            InputSource::Pen => (&self.pen_buttons, &self.macro_buttons),
            InputSource::Macro => (&self.macro_buttons, &self.pen_buttons),
        };
        if down {
            !mine.contains(&kind) && !other.contains(&kind)
        } else {
            let mine_remaining = mine
                .iter()
                .filter(|b| **b == kind)
                .count()
                .saturating_sub(1);
            mine_remaining == 0 && !other.contains(&kind)
        }
    }

    fn commit_button(&mut self, source: InputSource, kind: MouseButtonKind, down: bool) {
        let (mine, _) = self.button_lists(source);
        if down {
            mine.push(kind);
        } else if let Some(pos) = mine.iter().rposition(|b| *b == kind) {
            mine.remove(pos);
        }
    }
}

fn input_sync() -> &'static Mutex<InputSync> {
    static SYNC: OnceLock<Mutex<InputSync>> = OnceLock::new();
    SYNC.get_or_init(|| Mutex::new(InputSync::default()))
}

fn send_single_input(input: INPUT) -> EngineResult<()> {
    static UIPI_WARNED: AtomicBool = AtomicBool::new(false);

    let inputs = [input];
    // Clear any stale last-error from prior Win32 calls on this thread so a
    // UIPI-blocked SendInput (returns 0 without setting ERROR_ACCESS_DENIED)
    // is still recognized reliably.
    unsafe { SetLastError(NO_ERROR) };
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != 0 {
        return Ok(());
    }

    let err = windows::core::Error::from_thread();
    let access_denied = windows::core::HRESULT::from_win32(WIN32_ERROR_ACCESS_DENIED);
    if err.code().0 == 0 || err.code() == access_denied {
        if !UIPI_WARNED.swap(true, Ordering::Relaxed) {
            eprintln!(
                "[inject] SendInput returned 0 (blocked by Windows UIPI — an elevated window \
                 likely has focus); subsequent UIPI blocks will not be logged"
            );
        }
        return Err(EngineError::Win32(windows::core::Error::from(
            access_denied,
        )));
    }
    Err(EngineError::Win32(err))
}

fn send_key_synced(source: InputSource, vk: VIRTUAL_KEY, down: bool) -> EngineResult<()> {
    let mut sync = input_sync().lock().unwrap_or_else(|e| e.into_inner());
    let emit = sync.should_emit_key(source, vk, down);
    if down {
        if emit {
            send_key_raw(vk, true)?;
        }
        sync.commit_key(source, vk, true);
        Ok(())
    } else {
        sync.commit_key(source, vk, false);
        if emit {
            send_key_raw(vk, false)
        } else {
            Ok(())
        }
    }
}

fn send_mouse_button_synced(
    source: InputSource,
    kind: MouseButtonKind,
    down: bool,
) -> EngineResult<()> {
    let mut sync = input_sync().lock().unwrap_or_else(|e| e.into_inner());
    let emit = sync.should_emit_button(source, kind, down);
    if down {
        if emit {
            send_mouse_button_raw(kind, true)?;
        }
        sync.commit_button(source, kind, true);
        Ok(())
    } else {
        sync.commit_button(source, kind, false);
        if emit {
            send_mouse_button_raw(kind, false)
        } else {
            Ok(())
        }
    }
}

/// One `SendInput` keyboard event. `down=true` is keydown, `false` is keyup.
/// We use `SendInput` rather than the synthetic pointer path because
/// pen-button modifier keys must look like a real keyboard to apps like
/// Krita that only honour modifiers during ongoing pen contact (HANDOFF §2.3
/// #4).
fn send_key_raw(vk: VIRTUAL_KEY, down: bool) -> EngineResult<()> {
    let mapped = unsafe { MapVirtualKeyW(u32::from(vk.0), MAPVK_VK_TO_VSC_EX) };
    let scan = (mapped & 0xFF) as u16;
    let is_extended = matches!((mapped >> 8) & 0xFF, 0xE0 | 0xE1);

    let mut flags = if down {
        KEYBD_EVENT_FLAGS(0)
    } else {
        KEYEVENTF_KEYUP
    };
    if is_extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_single_input(input)
}

/// One `SendInput` mouse-button event for a `Binding::MouseButton`.
/// HANDOFF §2.3 #4 warned that mouse-button presses get filtered by Windows
/// Ink during in-stroke pen contact — it's still useful for off-stroke
/// barrel-button → right-click style mappings (Wacom Cintiq convention).
fn send_mouse_button_raw(kind: MouseButtonKind, down: bool) -> EngineResult<()> {
    let (flags, mouse_data): (MOUSE_EVENT_FLAGS, u32) = match (kind, down) {
        (MouseButtonKind::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MouseButtonKind::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (MouseButtonKind::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MouseButtonKind::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (MouseButtonKind::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MouseButtonKind::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MouseButtonKind::X1, true) => (MOUSEEVENTF_XDOWN, 1),
        (MouseButtonKind::X1, false) => (MOUSEEVENTF_XUP, 1),
        (MouseButtonKind::X2, true) => (MOUSEEVENTF_XDOWN, 2),
        (MouseButtonKind::X2, false) => (MOUSEEVENTF_XUP, 2),
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_single_input(input)
}

/// Detached host-owned worker thread executing [`OsAction::RunMacro`] to
/// completion so queued macros outlive proximity leave, profile swaps, and
/// session teardown without blocking the 120 Hz pen hot path.
fn host_macro_sender() -> &'static mpsc::SyncSender<Vec<MacroStep>> {
    static TX: OnceLock<mpsc::SyncSender<Vec<MacroStep>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Vec<MacroStep>>(MAX_QUEUED_MACROS);
        thread::Builder::new()
            .name("penflow-macro-runner".into())
            .spawn(move || {
                while let Ok(steps) = rx.recv() {
                    run_macro_to_completion(&steps);
                }
            })
            .expect("spawn penflow macro worker");
        tx
    })
}

fn enqueue_macro(steps: &[MacroStep]) {
    if let Err(mpsc::TrySendError::Full(_)) = host_macro_sender().try_send(steps.to_vec()) {
        eprintln!(
            "[inject] macro queue full ({MAX_QUEUED_MACROS} pending); dropping extra macro trigger"
        );
    }
}

fn run_macro_to_completion(steps: &[MacroStep]) {
    let mut open_keys: Vec<VIRTUAL_KEY> = Vec::new();
    let mut open_buttons: Vec<MouseButtonKind> = Vec::new();

    for step in steps.iter().take(MAX_MACRO_STEPS) {
        match step {
            MacroStep::KeyTap(keys) => {
                let mut pressed = Vec::with_capacity(keys.len());
                for vk in keys {
                    if send_key_synced(InputSource::Macro, *vk, true).is_ok() {
                        pressed.push(*vk);
                    }
                }
                for vk in pressed.into_iter().rev() {
                    let _ = send_key_synced(InputSource::Macro, vk, false);
                }
            }
            MacroStep::KeyDown(vk) => {
                if send_key_synced(InputSource::Macro, *vk, true).is_ok() {
                    open_keys.push(*vk);
                }
            }
            MacroStep::KeyUp(vk) => {
                let _ = send_key_synced(InputSource::Macro, *vk, false);
                if let Some(pos) = open_keys.iter().rposition(|k| k == vk) {
                    open_keys.remove(pos);
                }
            }
            MacroStep::MouseTap(kind) => {
                if send_mouse_button_synced(InputSource::Macro, *kind, true).is_ok() {
                    let _ = send_mouse_button_synced(InputSource::Macro, *kind, false);
                }
            }
            MacroStep::MouseDown(kind) => {
                if send_mouse_button_synced(InputSource::Macro, *kind, true).is_ok() {
                    open_buttons.push(*kind);
                }
            }
            MacroStep::MouseUp(kind) => {
                let _ = send_mouse_button_synced(InputSource::Macro, *kind, false);
                if let Some(pos) = open_buttons.iter().rposition(|b| b == kind) {
                    open_buttons.remove(pos);
                }
            }
            MacroStep::DelayMs(ms) => {
                let clamped = (*ms).min(MAX_MACRO_DELAY_MS);
                if clamped > 0 {
                    thread::sleep(Duration::from_millis(u64::from(clamped)));
                }
            }
        }
    }

    // Auto-release any unbalanced down steps in reverse order on completion.
    for kind in open_buttons.into_iter().rev() {
        let _ = send_mouse_button_synced(InputSource::Macro, kind, false);
    }
    for vk in open_keys.into_iter().rev() {
        let _ = send_key_synced(InputSource::Macro, vk, false);
    }
}

/// Move the legacy mouse cursor to a pen-tip pixel before/while a synthetic
/// mouse button is held. This keeps `SendInput` button events and pen samples
/// in the same screen position for apps that read the mouse cursor instead of
/// the pen pointer coordinates.
fn send_mouse_move_to(x: i32, y: i32) -> EngineResult<()> {
    let _guard = input_sync().lock().unwrap_or_else(|e| e.into_inner());
    let (vx, vy, vw, vh) = virtual_screen_rect();
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: normalize_absolute_mouse_coord(x, vx, vw),
                dy: normalize_absolute_mouse_coord(y, vy, vh),
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_single_input(input)
}

fn normalize_absolute_mouse_coord(pos: i32, origin: i32, span: i32) -> i32 {
    if span <= 1 {
        return 0;
    }

    let max_index = i64::from(span - 1);
    let rel = (i64::from(pos) - i64::from(origin)).clamp(0, max_index);
    ((rel * 65_535 + max_index / 2) / max_index) as i32
}

#[cfg(test)]
mod tests {
    use super::super::model::pen_pointer_flags;
    use super::super::TouchState;
    use super::*;
    use windows::Win32::UI::Input::Pointer::{
        POINTER_FLAG_DOWN, POINTER_FLAG_FIRSTBUTTON, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
        POINTER_FLAG_NEW, POINTER_FLAG_PRIMARY, POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    };

    #[test]
    fn input_sync_preserves_pen_modifier_during_macro_release() {
        let mut sync = InputSync::default();
        let ctrl = VIRTUAL_KEY(0x11);

        // Pen holds Ctrl -> emits physical down.
        assert!(sync.should_emit_key(InputSource::Pen, ctrl, true));
        sync.commit_key(InputSource::Pen, ctrl, true);

        // Macro taps Ctrl while pen holds it -> suppresses redundant down and up.
        assert!(!sync.should_emit_key(InputSource::Macro, ctrl, true));
        sync.commit_key(InputSource::Macro, ctrl, true);
        assert!(!sync.should_emit_key(InputSource::Macro, ctrl, false));
        sync.commit_key(InputSource::Macro, ctrl, false);

        // Pen releases Ctrl -> now emits physical up.
        assert!(sync.should_emit_key(InputSource::Pen, ctrl, false));
        sync.commit_key(InputSource::Pen, ctrl, false);
    }

    #[test]
    fn input_sync_defers_pen_release_while_macro_holds_key() {
        let mut sync = InputSync::default();
        let shift = VIRTUAL_KEY(0x10);

        sync.commit_key(InputSource::Pen, shift, true);
        sync.commit_key(InputSource::Macro, shift, true);

        // Pen releases while macro still holds Shift -> defer physical up.
        assert!(!sync.should_emit_key(InputSource::Pen, shift, false));
        sync.commit_key(InputSource::Pen, shift, false);

        // Macro finishes -> now emits physical up.
        assert!(sync.should_emit_key(InputSource::Macro, shift, false));
        sync.commit_key(InputSource::Macro, shift, false);
    }

    #[test]
    fn pen_flags_hover_arrival() {
        let f = pen_pointer_flags(false, false, true, false);
        assert!(f & POINTER_FLAG_NEW != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INRANGE != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_UPDATE != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INCONTACT == POINTER_FLAGS(0));
    }

    #[test]
    fn pen_flags_contact_arrival_without_hover() {
        let f = pen_pointer_flags(false, false, true, true);
        assert!(f & POINTER_FLAG_NEW != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_DOWN != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INCONTACT != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_FIRSTBUTTON != POINTER_FLAGS(0));
    }

    #[test]
    fn pen_flags_hover_to_contact_emits_down() {
        let f = pen_pointer_flags(true, false, true, true);
        assert!(f & POINTER_FLAG_DOWN != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_NEW == POINTER_FLAGS(0));
    }

    #[test]
    fn pen_flags_contact_continuing_emits_update() {
        let f = pen_pointer_flags(true, true, true, true);
        assert!(f & POINTER_FLAG_UPDATE != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_DOWN == POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INCONTACT != POINTER_FLAGS(0));
    }

    #[test]
    fn pen_flags_contact_to_hover_emits_up_inrange() {
        let f = pen_pointer_flags(true, true, true, false);
        assert!(f & POINTER_FLAG_UP != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INRANGE != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INCONTACT == POINTER_FLAGS(0));
    }

    #[test]
    fn pen_flags_leave_proximity_drops_inrange() {
        let f = pen_pointer_flags(true, false, false, false);
        assert!(f & POINTER_FLAG_UP != POINTER_FLAGS(0));
        assert!(f & POINTER_FLAG_INRANGE == POINTER_FLAGS(0));
    }

    #[test]
    fn pen_flags_always_primary() {
        let cases = [
            (false, false, true, false),
            (false, false, true, true),
            (true, false, true, true),
            (true, true, true, true),
            (true, true, true, false),
            (true, false, false, false),
            (true, true, false, false),
        ];
        for (wr, wc, r, c) in cases {
            let f = pen_pointer_flags(wr, wc, r, c);
            assert!(
                f & POINTER_FLAG_PRIMARY != POINTER_FLAGS(0),
                "missing PRIMARY for (was_range={wr}, was_contact={wc}, range={r}, contact={c})"
            );
        }
    }

    #[test]
    fn absolute_mouse_coord_maps_virtual_desktop_edges() {
        assert_eq!(normalize_absolute_mouse_coord(-100, -100, 200), 0);
        assert_eq!(normalize_absolute_mouse_coord(99, -100, 200), 65_535);
        assert_eq!(normalize_absolute_mouse_coord(-101, -100, 200), 0);
        assert_eq!(normalize_absolute_mouse_coord(100, -100, 200), 65_535);
    }

    #[test]
    fn create_injector() {
        match InputInjector::new() {
            Ok(_) => {}
            Err(EngineError::Win32(e)) => {
                eprintln!("[skip] InputInjector unavailable in this context: {e:?}");
            }
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn pen_and_touch_smoke() {
        if std::env::var("PENFLOW_LIVE_INJECT").as_deref() != Ok("1") {
            eprintln!("[skip] set PENFLOW_LIVE_INJECT=1 to inject into the live desktop");
            return;
        }
        let mut inj = match InputInjector::new() {
            Ok(i) => i,
            Err(EngineError::Win32(e)) => {
                eprintln!("[skip] InputInjector unavailable: {e:?}");
                return;
            }
            Err(other) => panic!("unexpected: {other:?}"),
        };

        let pen = PenSample {
            x: 1,
            y: 1,
            x_logical: 1,
            y_logical: 1,
            pressure: 0.0,
            tilt_x_deg: 0,
            tilt_y_deg: 0,
            in_range: true,
            in_contact: false,
            eraser: false,
            buttons: 0,
            captured_at: None,
        };
        inj.inject_pen(&pen).expect("pen hover");

        let touch_down = vec![TouchPoint {
            id: 1,
            x: 1,
            y: 1,
            state: TouchState::Update,
        }];
        inj.inject_touch(&touch_down).expect("touch down");
        inj.inject_touch(&[]).expect("touch up");
    }
}
