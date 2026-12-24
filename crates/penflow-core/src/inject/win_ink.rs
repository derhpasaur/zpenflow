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

use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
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
    InjectSyntheticPointerInput, POINTER_FLAGS, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
    POINTER_FLAG_SECONDBUTTON, POINTER_FLAG_UP, POINTER_INFO, POINTER_PEN_INFO, POINTER_TOUCH_INFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE,
    PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, PT_TOUCH, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, TOUCH_MASK_CONTACTAREA,
};

use crate::error::{EngineError, EngineResult};

use super::binding::{
    MacroStep, MouseButtonKind, PenButtonProfile, MAX_MACRO_DELAY_MS, MAX_MACRO_STEPS,
};
use super::model::{
    InputModel, InputSink, OsAction, PenBackendKind, SavedTouch, SyntheticPenFrame, TouchFrame,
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
        if let Err(e) = self.apply(&actions) {
            eprintln!("[inject] releasing previous pen bindings on profile change failed: {e:?}");
        }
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
        let outcome = self.apply_tracked(&actions);
        if !outcome.pointer_failed {
            return outcome.result;
        }
        if outcome.applied_flush {
            // Windows already accepted an out-of-range flush frame; do not
            // restore the pre-flush in-range/contact state.
            self.model.set_backend(self.model.backend());
        } else {
            self.model.restore_pen_lifecycle(before);
        }
        // The pen device went away for good (VMulti uninstalled or
        // disabled): carry on with the one that is left.
        match self.sink.pen_backend() {
            Some(now) if now != self.model.backend() => {
                eprintln!(
                    "[inject] {} is gone; pen input continues on the {now}",
                    self.model.backend()
                );
                self.model.set_backend(now);
                let reset_lifecycle = self.model.pen_lifecycle();
                let actions = self.model.pen(sample);
                let retry = self.apply_tracked(&actions);
                // Roll back only if the fallback pointer frame itself failed; a non-pointer
                // error (e.g. UIPI-blocked SendInput) must not undo a delivered pen frame.
                if retry.pointer_failed {
                    if retry.applied_flush {
                        self.model.set_backend(now);
                    } else {
                        self.model.restore_pen_lifecycle(reset_lifecycle);
                    }
                }
                retry.result
            }
            _ => outcome.result,
        }
    }

    /// Inject a multi-touch snapshot (contacts currently down).
    pub fn inject_touch(&mut self, snapshot: &[TouchPoint]) -> EngineResult<()> {
        let mut synced = self.model.touch_state();
        let actions = self.model.touch(snapshot);
        let outcome = self.apply_tracked(&actions);
        if outcome.pointer_failed {
            for frames in actions
                .iter()
                .filter_map(|a| match a {
                    OsAction::SyntheticTouch(frames) => Some(frames),
                    _ => None,
                })
                .take(outcome.applied_touch_batches)
            {
                apply_touch_frames_to_saved(&mut synced, frames);
            }
            self.model.restore_touch_state(synced);
        }
        outcome.result
    }

    fn apply(&mut self, actions: &[OsAction]) -> EngineResult<()> {
        self.apply_tracked(actions).result
    }

    /// Apply a batch front to back. Every action is attempted even if an
    /// earlier one fails (a failed key-down must not swallow the pen frame
    /// that follows it), except that once a pen frame fails, remaining pen
    /// frames in the same batch are skipped (and similarly for touch batches)
    /// to avoid half-transitioned state.
    fn apply_tracked(&mut self, actions: &[OsAction]) -> ApplyOutcome {
        let mut first_err = None;
        let mut pointer_failed = false;
        let mut pen_failed = false;
        let mut touch_failed = false;
        let mut applied_flush = false;
        let mut applied_touch_batches = 0usize;
        for a in actions {
            let is_pen_frame = matches!(a, OsAction::SyntheticPen(_) | OsAction::VMultiPen(_));
            let is_touch_frame = matches!(a, OsAction::SyntheticTouch(_));
            if (is_pen_frame && pen_failed) || (is_touch_frame && touch_failed) {
                continue;
            }
            match self.sink.apply(a) {
                Ok(()) => {
                    if is_touch_frame {
                        applied_touch_batches += 1;
                    }
                    if matches!(a, OsAction::VMultiPen(r) if !r.in_range)
                        || matches!(
                            a,
                            OsAction::SyntheticPen(f)
                                if (f.flags & POINTER_FLAG_INRANGE) == POINTER_FLAGS(0)
                        )
                    {
                        applied_flush = true;
                    }
                }
                Err(e) => {
                    pointer_failed |= is_pen_frame || is_touch_frame;
                    if is_pen_frame {
                        pen_failed = true;
                    }
                    if is_touch_frame {
                        touch_failed = true;
                    }
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
            }
        }
        ApplyOutcome {
            result: match first_err {
                Some(e) => Err(e),
                None => Ok(()),
            },
            pointer_failed,
            applied_flush,
            applied_touch_batches,
        }
    }
}

struct ApplyOutcome {
    result: EngineResult<()>,
    pointer_failed: bool,
    applied_flush: bool,
    applied_touch_batches: usize,
}

fn apply_touch_frames_to_saved(state: &mut SavedTouch, frames: &[TouchFrame]) {
    for f in frames {
        if (f.flags & POINTER_FLAG_UP) != POINTER_FLAGS(0) {
            state.remove(&f.id);
        } else {
            state.insert(f.id, (f.x, f.y));
        }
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
        let reopen_err = match VMultiPen::open() {
            Ok(mut v) => match v.write_pen(report) {
                Ok(()) => {
                    eprintln!("[inject] VMulti write failed ({first}); reopened the device");
                    self.vmulti = Some(v);
                    return Ok(());
                }
                Err(e) => format!("retry write failed: {e}"),
            },
            Err(e) => format!("reopen failed: {e}"),
        };
        eprintln!("[inject] VMulti write failed ({first}) and {reopen_err}");
        self.vmulti = None;
        Err(match first {
            crate::inject::vmulti::VMultiError::Win32(w)
            | crate::inject::vmulti::VMultiError::Rejected(w) => EngineError::Win32(w),
            crate::inject::vmulti::VMultiError::NotFound => device_not_connected_error(),
        })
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
        release_stale_pen_sync();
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
    let in_contact = (f.flags & POINTER_FLAG_INCONTACT) != POINTER_FLAGS(0);
    let barrel = (f.flags & POINTER_FLAG_SECONDBUTTON) != POINTER_FLAGS(0);
    let mut pen_flags = 0u32;
    if f.inverted {
        pen_flags |= PEN_FLAG_INVERTED;
        if in_contact {
            pen_flags |= PEN_FLAG_ERASER;
        }
    }
    if barrel {
        pen_flags |= PEN_FLAG_BARREL;
    }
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
        penFlags: pen_flags,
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
    if frames.len() > MAX_TOUCH_CONTACTS as usize {
        return Err(EngineError::Win32(windows::core::Error::from(
            windows::core::HRESULT::from_win32(87),
        )));
    }
    // Query once per snapshot so every contact shares the same virtual-screen
    // origin even across mid-session monitor arrangement changes.
    let (vx, vy, vw, vh) = virtual_screen_rect();
    let infos: Vec<POINTER_TYPE_INFO> = frames
        .iter()
        .map(|f| make_touch_info(f.id, f.x, f.y, f.flags, vx, vy, vw, vh))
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
#[allow(clippy::too_many_arguments)]
fn make_touch_info(
    id: u32,
    x: i32,
    y: i32,
    flags: POINTER_FLAGS,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
) -> POINTER_TYPE_INFO {
    let kx = if vw > 0 {
        (x - vx).clamp(0, vw - 1)
    } else {
        x - vx
    };
    let ky = if vh > 0 {
        (y - vy).clamp(0, vh - 1)
    } else {
        y - vy
    };
    let is_up = (flags & POINTER_FLAG_UP) != POINTER_FLAGS(0);
    let (touch_mask, contact_rect) = if is_up {
        (0, windows::Win32::Foundation::RECT::default())
    } else {
        let left = (kx - 4).max(0);
        let top = (ky - 4).max(0);
        let right = if vw > 0 { (kx + 4).min(vw) } else { kx + 4 };
        let bottom = if vh > 0 { (ky + 4).min(vh) } else { ky + 4 };
        (
            TOUCH_MASK_CONTACTAREA,
            windows::Win32::Foundation::RECT {
                left,
                top,
                right,
                bottom,
            },
        )
    };
    let touch_info = POINTER_TOUCH_INFO {
        pointerInfo: POINTER_INFO {
            pointerType: PT_TOUCH,
            pointerId: id,
            pointerFlags: flags,
            ptPixelLocation: POINT { x: kx, y: ky },
            ptPixelLocationRaw: POINT { x: kx, y: ky },
            ..Default::default()
        },
        touchFlags: 0,
        touchMask: touch_mask,
        rcContact: contact_rect,
        rcContactRaw: contact_rect,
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
            mine.iter().filter(|k| **k == vk).count() == 1 && !other.contains(&vk)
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
            mine.iter().filter(|b| **b == kind).count() == 1 && !other.contains(&kind)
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
    const UIPI_WARN_COOLDOWN: Duration = Duration::from_secs(30);
    static UIPI_LAST_WARN: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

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
        let mut last = UIPI_LAST_WARN
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if last.map_or(true, |t| t.elapsed() >= UIPI_WARN_COOLDOWN) {
            eprintln!(
                "[inject] SendInput returned 0 (blocked by Windows UIPI — an elevated window \
                 likely has focus); rate-limiting further warnings for 30s"
            );
            *last = Some(Instant::now());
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
        let res = if emit {
            send_key_raw(vk, false)
        } else {
            Ok(())
        };
        sync.commit_key(source, vk, false);
        res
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
        let res = if emit {
            send_mouse_button_raw(kind, false)
        } else {
            Ok(())
        };
        sync.commit_button(source, kind, false);
        res
    }
}

/// Best-effort cleanup of any pen keys/buttons left in process-global
/// `InputSync` after `InputInjector::drop`, so a transient UIPI failure in
/// one session cannot wedge future sessions. Keys/buttons currently held by
/// the macro worker are left untouched.
fn release_stale_pen_sync() {
    let mut sync = input_sync().lock().unwrap_or_else(|e| e.into_inner());
    let keys = std::mem::take(&mut sync.pen_keys);
    let mut released_keys = Vec::new();
    for vk in keys.into_iter().rev() {
        if released_keys.contains(&vk) || sync.macro_keys.contains(&vk) {
            continue;
        }
        released_keys.push(vk);
        if let Err(e) = send_key_raw(vk, false) {
            eprintln!(
                "[inject] teardown release for stale pen key 0x{:04X} failed: {e:?}; clearing tracking",
                vk.0
            );
        }
    }
    let buttons = std::mem::take(&mut sync.pen_buttons);
    let mut released_buttons = Vec::new();
    for kind in buttons.into_iter().rev() {
        if released_buttons.contains(&kind) || sync.macro_buttons.contains(&kind) {
            continue;
        }
        released_buttons.push(kind);
        if let Err(e) = send_mouse_button_raw(kind, false) {
            eprintln!(
                "[inject] teardown release for stale pen button {kind:?} failed: {e:?}; clearing tracking"
            );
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

/// One `SendInput` mouse-button event for a `Binding::Mouse`.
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
    match host_macro_sender().try_send(steps.to_vec()) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => {
            eprintln!(
                "[inject] macro queue full ({MAX_QUEUED_MACROS} pending); dropping extra macro trigger"
            );
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            eprintln!("[inject] macro worker thread stopped unexpectedly; dropping macro trigger");
        }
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
    use super::super::binding::{Binding, TriggerMode};
    use super::super::model::pen_pointer_flags;
    use super::super::TouchState;
    use super::*;
    use windows::Win32::UI::Input::Pointer::{
        POINTER_FLAG_CONFIDENCE, POINTER_FLAG_DOWN, POINTER_FLAG_FIRSTBUTTON, POINTER_FLAG_NEW,
        POINTER_FLAG_PRIMARY, POINTER_FLAG_UPDATE,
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
    fn input_sync_does_not_emit_spurious_up_on_zero_count() {
        let sync = InputSync::default();
        let ctrl = VIRTUAL_KEY(0x11);
        assert!(!sync.should_emit_key(InputSource::Pen, ctrl, false));
        assert!(!sync.should_emit_button(InputSource::Macro, MouseButtonKind::Right, false));
    }

    struct ScriptedSink {
        backend: PenBackendKind,
        results: std::collections::VecDeque<EngineResult<()>>,
    }

    impl InputSink for ScriptedSink {
        fn apply(&mut self, _action: &OsAction) -> EngineResult<()> {
            self.results.pop_front().unwrap_or(Ok(()))
        }

        fn pen_backend(&self) -> Option<PenBackendKind> {
            Some(self.backend)
        }
    }

    fn test_pen(in_range: bool, in_contact: bool, eraser: bool) -> PenSample {
        PenSample {
            x: 100,
            y: 100,
            x_logical: 100,
            y_logical: 100,
            pressure: if in_contact { 0.5 } else { 0.0 },
            tilt_x_deg: 0,
            tilt_y_deg: 0,
            in_range,
            in_contact,
            eraser,
            buttons: 0,
            captured_at: None,
        }
    }

    #[test]
    fn inject_pen_fallback_retry_failure_restores_reset_lifecycle() {
        let sink = ScriptedSink {
            backend: PenBackendKind::SyntheticPointer,
            results: std::collections::VecDeque::from([
                Ok(()),
                Err(device_not_connected_error()),
                Err(device_not_connected_error()),
            ]),
        };
        let mut inj = InputInjector::with_sink(PenBackendKind::VMulti, Box::new(sink));
        inj.inject_pen(&test_pen(true, true, false)).unwrap();
        assert!(inj.model().pen_in_range());

        let _ = inj.inject_pen(&test_pen(true, true, false));
        assert_eq!(inj.pen_backend(), PenBackendKind::SyntheticPointer);
        assert!(!inj.model().pen_in_range());
        assert!(!inj.model().pen_in_contact());
    }

    #[test]
    fn inject_pen_partial_failure_after_flush_does_not_restore_in_range() {
        let sink = ScriptedSink {
            backend: PenBackendKind::SyntheticPointer,
            results: std::collections::VecDeque::from([
                Ok(()),
                Ok(()),
                Err(device_not_connected_error()),
            ]),
        };
        let mut inj = InputInjector::with_sink(PenBackendKind::SyntheticPointer, Box::new(sink));
        inj.inject_pen(&test_pen(true, true, false)).unwrap();
        assert!(inj.model().pen_in_range());

        // Eraser toggle emits [flush(Ok), frame(Err)]; model must stay out of range.
        let _ = inj.inject_pen(&test_pen(true, true, true));
        assert!(!inj.model().pen_in_range());
        assert!(!inj.model().pen_in_contact());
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
    fn touch_overflow_splits_and_partial_failure_commits_lifts() {
        let sink = ScriptedSink {
            backend: PenBackendKind::SyntheticPointer,
            results: std::collections::VecDeque::from([
                Ok(()),
                Ok(()),
                Err(device_not_connected_error()),
                Ok(()),
            ]),
        };
        let mut inj = InputInjector::with_sink(PenBackendKind::SyntheticPointer, Box::new(sink));
        let ten: Vec<TouchPoint> = (1..=10)
            .map(|id| TouchPoint {
                id,
                x: id as i32 * 10,
                y: 20,
                state: TouchState::Update,
            })
            .collect();
        inj.inject_touch(&ten).unwrap();

        let next: Vec<TouchPoint> = (2..=11)
            .map(|id| TouchPoint {
                id,
                x: id as i32 * 10,
                y: 30,
                state: TouchState::Update,
            })
            .collect();
        assert!(inj.inject_touch(&next).is_err());

        let pos = inj.model().touch_state();
        assert_eq!(pos.len(), 9);
        assert!(!pos.contains_key(&1));
        assert!(!pos.contains_key(&11));

        inj.inject_touch(&next).unwrap();
        let pos = inj.model().touch_state();
        assert_eq!(pos.len(), 10);
        assert!(pos.contains_key(&11));
    }

    #[test]
    fn touch_full_replacement_splits_lift_and_down() {
        let mut model = InputModel::new(PenBackendKind::SyntheticPointer);
        let _ = model.touch(&[TouchPoint {
            id: 1,
            x: 10,
            y: 10,
            state: TouchState::Update,
        }]);
        let actions = model.touch(&[TouchPoint {
            id: 2,
            x: 50,
            y: 50,
            state: TouchState::Update,
        }]);
        assert_eq!(actions.len(), 2);
        match (&actions[0], &actions[1]) {
            (OsAction::SyntheticTouch(lift), OsAction::SyntheticTouch(down)) => {
                assert_eq!(lift.len(), 1);
                assert_eq!(lift[0].id, 1);
                assert_eq!(lift[0].flags, POINTER_FLAG_UP);
                assert_eq!(down.len(), 1);
                assert_eq!(down[0].id, 2);
                assert_eq!(
                    down[0].flags,
                    POINTER_FLAG_INRANGE
                        | POINTER_FLAG_INCONTACT
                        | POINTER_FLAG_CONFIDENCE
                        | POINTER_FLAG_DOWN
                );
            }
            other => panic!("expected two SyntheticTouch batches, got {other:?}"),
        }
        assert!(model.touch_state().contains_key(&2));
        assert!(!model.touch_state().contains_key(&1));
    }

    #[test]
    fn pen_out_of_range_clears_contact_and_skips_mouse_move() {
        let mut model = InputModel::new(PenBackendKind::SyntheticPointer);
        model.set_release_on_leave(false);
        let profile = PenButtonProfile {
            barrel_1: Binding::Mouse {
                button: MouseButtonKind::Right,
                mode: TriggerMode::Hold,
            },
            ..Default::default()
        };
        let _ = model.set_pen_profile(profile);

        let mut held_in_range = test_pen(true, false, false);
        held_in_range.buttons = 0b001;
        let _ = model.pen(&held_in_range);

        let mut leave = test_pen(false, true, false);
        leave.x = 0;
        leave.y = 0;
        leave.buttons = 0b001;
        let actions = model.pen(&leave);
        assert!(!model.pen_in_contact());
        assert!(!actions
            .iter()
            .any(|a| matches!(a, OsAction::MouseMove { .. })));

        let hover = model.pen(&test_pen(true, false, false));
        let frame = hover
            .iter()
            .find_map(|a| match a {
                OsAction::SyntheticPen(f) => Some(*f),
                _ => None,
            })
            .expect("hover pen frame");
        assert!(frame.flags & POINTER_FLAG_NEW != POINTER_FLAGS(0));
        assert!(frame.flags & POINTER_FLAG_UPDATE != POINTER_FLAGS(0));
        assert!(frame.flags & POINTER_FLAG_UP == POINTER_FLAGS(0));
    }

    #[test]
    fn make_touch_info_sets_contact_area_and_clamps_bounds() {
        let info = make_touch_info(1, 2000, 1200, POINTER_FLAG_DOWN, -100, -50, 1920, 1080);
        let touch = unsafe { info.Anonymous.touchInfo };
        assert_eq!(touch.touchMask, TOUCH_MASK_CONTACTAREA);
        assert_eq!(touch.pointerInfo.ptPixelLocation.x, 1919);
        assert_eq!(touch.pointerInfo.ptPixelLocation.y, 1079);
        assert_eq!(touch.pointerInfo.ptPixelLocationRaw.x, 1919);
        assert_eq!(touch.pointerInfo.ptPixelLocationRaw.y, 1079);
        assert_eq!(touch.rcContact.left, 1915);
        assert_eq!(touch.rcContact.top, 1075);
        assert_eq!(touch.rcContact.right, 1920);
        assert_eq!(touch.rcContact.bottom, 1080);
        assert_eq!(touch.rcContactRaw.left, 1915);
        assert_eq!(touch.rcContactRaw.top, 1075);
        assert_eq!(touch.rcContactRaw.right, 1920);
        assert_eq!(touch.rcContactRaw.bottom, 1080);

        let up = make_touch_info(1, 2000, 1200, POINTER_FLAG_UP, -100, -50, 1920, 1080);
        let up_touch = unsafe { up.Anonymous.touchInfo };
        assert_eq!(up_touch.touchMask, 0);
        assert_eq!(up_touch.rcContact.left, 0);
        assert_eq!(up_touch.rcContact.top, 0);
        assert_eq!(up_touch.rcContact.right, 0);
        assert_eq!(up_touch.rcContact.bottom, 0);
        assert_eq!(up_touch.rcContactRaw.right, 0);
        assert_eq!(up_touch.rcContactRaw.bottom, 0);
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
