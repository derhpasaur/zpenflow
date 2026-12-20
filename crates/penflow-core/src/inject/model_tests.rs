//! Scenario tests for [`InputModel`] / [`InputInjector`].
//!
//! Each test scripts a pen/touch sequence the way the Android client would
//! send it and asserts the exact OS action stream. Bug reproductions are
//! named after the issue they cover.

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_E, VK_SHIFT, VK_SPACE};
use windows::Win32::UI::Input::Pointer::{
    POINTER_FLAGS, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
    POINTER_FLAG_NEW, POINTER_FLAG_SECONDBUTTON, POINTER_FLAG_UP,
};

use super::*;
use crate::error::EngineError;
use crate::inject::binding::{Binding, MacroStep, MouseButtonKind, PenButtonProfile, TriggerMode};
use crate::inject::win_ink::InputInjector;
use crate::inject::{PenSample, TouchPoint, TouchState};

// ---------------------------------------------------------------- helpers

/// Wire-level pen sample builder mirroring `session::read_loop`'s mapping
/// from Android phases (0 hover, 1 down, 2 move, 3 up, 4 leave).
fn sample(phase: u8, x: i32, y: i32, pressure: f32, buttons: u8) -> PenSample {
    PenSample {
        x,
        y,
        x_logical: x as u16,
        y_logical: y as u16,
        pressure,
        tilt_x_deg: 0,
        tilt_y_deg: 0,
        in_range: phase != 4,
        in_contact: matches!(phase, 1 | 2),
        eraser: false,
        buttons,
        captured_at: None,
    }
}
fn hover(x: i32, y: i32, buttons: u8) -> PenSample {
    sample(0, x, y, 0.0, buttons)
}
fn down(x: i32, y: i32, buttons: u8) -> PenSample {
    sample(1, x, y, 0.5, buttons)
}
fn moved(x: i32, y: i32, buttons: u8) -> PenSample {
    sample(2, x, y, 0.5, buttons)
}
fn up(x: i32, y: i32, buttons: u8) -> PenSample {
    sample(3, x, y, 0.0, buttons)
}
fn leave(x: i32, y: i32, buttons: u8) -> PenSample {
    sample(4, x, y, 0.0, buttons)
}

fn profile(b1: Binding, b2: Binding, b3: Binding) -> PenButtonProfile {
    PenButtonProfile {
        barrel_1: b1,
        barrel_2: b2,
        tertiary: b3,
        tip_threshold: 0.0,
        tilt_sensitivity: 1.0,
    }
}

/// Model for a client whose `leave` is a real proximity exit (protocol >= 1).
fn model_with_real_leave(backend: PenBackendKind, p: PenButtonProfile) -> InputModel {
    let mut m = model_with(backend, p);
    m.set_release_on_leave(true);
    m
}

fn model_with(backend: PenBackendKind, p: PenButtonProfile) -> InputModel {
    let mut m = InputModel::new(backend);
    assert!(m.set_pen_profile(p).is_empty());
    m
}

/// Only the non-pen-frame actions (keys / mouse), for binding assertions.
fn input_actions(actions: &[OsAction]) -> Vec<OsAction> {
    actions
        .iter()
        .filter(|a| {
            matches!(
                a,
                OsAction::Key { .. } | OsAction::MouseButton { .. } | OsAction::MouseMove { .. }
            )
        })
        .cloned()
        .collect()
}

fn key(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY, down: bool) -> OsAction {
    OsAction::Key { vk, down }
}
fn mbtn(kind: MouseButtonKind, down: bool) -> OsAction {
    OsAction::MouseButton { kind, down }
}

fn pen_frames(actions: &[OsAction]) -> Vec<SyntheticPenFrame> {
    actions
        .iter()
        .filter_map(|a| match a {
            OsAction::SyntheticPen(f) => Some(*f),
            _ => None,
        })
        .collect()
}

fn vmulti_reports(actions: &[OsAction]) -> Vec<VMultiPenSample> {
    actions
        .iter()
        .filter_map(|a| match a {
            OsAction::VMultiPen(r) => Some(*r),
            _ => None,
        })
        .collect()
}

fn has(flags: POINTER_FLAGS, f: POINTER_FLAGS) -> bool {
    flags & f != POINTER_FLAGS(0)
}

/// Keys and mouse buttons that end up held after replaying `actions`.
fn still_held(actions: &[OsAction]) -> Vec<String> {
    use std::collections::BTreeSet;
    let mut held = BTreeSet::new();
    for a in actions {
        match a {
            OsAction::Key { vk, down } => {
                let k = format!("key:{}", vk.0);
                if *down {
                    held.insert(k);
                } else {
                    held.remove(&k);
                }
            }
            OsAction::MouseButton { kind, down } => {
                let k = format!("mouse:{kind:?}");
                if *down {
                    held.insert(k);
                } else {
                    held.remove(&k);
                }
            }
            _ => {}
        }
    }
    held.into_iter().collect()
}

fn run(m: &mut InputModel, seq: &[PenSample]) -> Vec<OsAction> {
    seq.iter().flat_map(|s| m.pen(s)).collect()
}

// ------------------------------------------------- existing behaviour

#[test]
fn key_hold_presses_on_rising_edge_and_releases_in_reverse() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(
            Binding::Shortcut {
                keys: vec![VK_CONTROL, VK_SHIFT],
                mode: TriggerMode::Hold,
            },
            Binding::None,
            Binding::None,
        ),
    );
    let a = run(
        &mut m,
        &[hover(10, 10, 0), hover(10, 10, 1), hover(11, 10, 1)],
    );
    assert_eq!(
        input_actions(&a),
        vec![key(VK_CONTROL, true), key(VK_SHIFT, true)]
    );
    let a = run(&mut m, &[hover(12, 10, 0)]);
    assert_eq!(
        input_actions(&a),
        vec![key(VK_SHIFT, false), key(VK_CONTROL, false)]
    );
}

#[test]
fn key_tap_fires_once_per_press() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(
            Binding::None,
            Binding::None,
            Binding::Shortcut {
                keys: vec![VK_E],
                mode: TriggerMode::Tap,
            },
        ),
    );
    let a = run(
        &mut m,
        &[hover(0, 0, 0b100), hover(0, 0, 0b100), hover(0, 0, 0)],
    );
    assert_eq!(input_actions(&a), vec![key(VK_E, true), key(VK_E, false)]);
}

#[test]
fn mouse_button_binding_moves_cursor_to_pen_then_clicks() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(
            Binding::Mouse {
                button: MouseButtonKind::Middle,
                mode: TriggerMode::Hold,
            },
            Binding::None,
            Binding::None,
        ),
    );
    let a = run(&mut m, &[hover(5, 6, 1)]);
    assert_eq!(
        input_actions(&a),
        vec![
            OsAction::MouseMove { x: 5, y: 6 },
            mbtn(MouseButtonKind::Middle, true)
        ]
    );
    let a = run(&mut m, &[hover(7, 8, 0)]);
    assert_eq!(
        input_actions(&a),
        vec![
            OsAction::MouseMove { x: 7, y: 8 },
            mbtn(MouseButtonKind::Middle, false)
        ]
    );
}

#[test]
fn vmulti_report_never_carries_native_barrel_bit() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(Binding::None, Binding::None, Binding::None),
    );
    for a in run(&mut m, &[hover(0, 0, 1), down(0, 0, 1), moved(1, 1, 3)]) {
        if let OsAction::VMultiPen(r) = a {
            assert!(!r.barrel, "native barrel bit would add a right-click");
        }
    }
}

#[test]
fn synthetic_stroke_emits_new_down_update_up() {
    let mut m = model_with(
        PenBackendKind::SyntheticPointer,
        profile(Binding::None, Binding::None, Binding::None),
    );
    let f = pen_frames(&run(
        &mut m,
        &[
            hover(0, 0, 0),
            down(1, 1, 0),
            moved(2, 2, 0),
            up(2, 2, 0),
            leave(2, 2, 0),
        ],
    ));
    assert_eq!(f.len(), 5);
    assert!(has(f[0].flags, POINTER_FLAG_NEW));
    assert!(has(f[1].flags, POINTER_FLAG_DOWN));
    assert!(has(f[2].flags, POINTER_FLAG_INCONTACT));
    assert!(has(f[3].flags, POINTER_FLAG_UP) && has(f[3].flags, POINTER_FLAG_INRANGE));
    assert!(has(f[4].flags, POINTER_FLAG_UP) && !has(f[4].flags, POINTER_FLAG_INRANGE));
}

#[test]
fn touch_snapshots_diff_into_down_update_up() {
    let mut m = InputModel::new(PenBackendKind::VMulti);
    let tp = |id, x| TouchPoint {
        id,
        x,
        y: 0,
        state: TouchState::Update,
    };
    let a = m.touch(&[tp(1, 0)]);
    let b = m.touch(&[tp(1, 1), tp(2, 5)]);
    let c = m.touch(&[]);
    let frames = |v: Vec<OsAction>| match v.as_slice() {
        [OsAction::SyntheticTouch(f)] => f.clone(),
        other => panic!("expected one touch batch, got {other:?}"),
    };
    let (a, b, c) = (frames(a), frames(b), frames(c));
    assert!(has(a[0].flags, POINTER_FLAG_DOWN));
    assert!(!has(b[0].flags, POINTER_FLAG_DOWN) && has(b[1].flags, POINTER_FLAG_DOWN));
    assert_eq!(c.len(), 2);
    assert!(c.iter().all(|f| has(f.flags, POINTER_FLAG_UP)));
    assert!(m.touch(&[]).is_empty());
}

/// Synthetic `PT_TOUCH` frames use Win32's expected input flags:
/// `INRANGE | INCONTACT | CONFIDENCE | (DOWN|UPDATE)` while active,
/// and bare `UP` on lift (letting Windows manage `NEW`, `FIRSTBUTTON`,
/// and `PRIMARY`).
#[test]
fn touch_frames_use_win32_synthetic_flags() {
    use windows::Win32::UI::Input::Pointer::{
        POINTER_FLAGS, POINTER_FLAG_CONFIDENCE, POINTER_FLAG_DOWN, POINTER_FLAG_FIRSTBUTTON,
        POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_NEW, POINTER_FLAG_PRIMARY,
        POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    };
    let mut m = InputModel::new(PenBackendKind::VMulti);
    let tp = |id| TouchPoint {
        id,
        x: 0,
        y: 0,
        state: TouchState::Update,
    };
    let frames = |v: Vec<OsAction>| match v.as_slice() {
        [OsAction::SyntheticTouch(f)] => f.clone(),
        other => panic!("expected one touch batch, got {other:?}"),
    };
    let expected_down =
        POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_CONFIDENCE | POINTER_FLAG_DOWN;
    let expected_update = POINTER_FLAG_INRANGE
        | POINTER_FLAG_INCONTACT
        | POINTER_FLAG_CONFIDENCE
        | POINTER_FLAG_UPDATE;
    let forbidden = POINTER_FLAG_NEW | POINTER_FLAG_FIRSTBUTTON | POINTER_FLAG_PRIMARY;

    let first = frames(m.touch(&[tp(7)]));
    assert_eq!(first[0].flags, expected_down);
    assert_eq!(first[0].flags & forbidden, POINTER_FLAGS(0));

    let two = frames(m.touch(&[tp(3), tp(7)]));
    assert_eq!(two[0].id, 3);
    assert_eq!(two[0].flags, expected_down);
    assert_eq!(two[1].id, 7);
    assert_eq!(two[1].flags, expected_update);

    let lift_one = frames(m.touch(&[tp(3)]));
    assert_eq!(lift_one[0].id, 3);
    assert_eq!(lift_one[0].flags, expected_update);
    assert_eq!(lift_one[1].id, 7);
    assert_eq!(lift_one[1].flags, POINTER_FLAG_UP);

    let lift_all = frames(m.touch(&[]));
    assert_eq!(lift_all.len(), 1);
    assert_eq!(lift_all[0].id, 3);
    assert_eq!(lift_all[0].flags, POINTER_FLAG_UP);
}

/// More contacts than the touch device takes are not injected.
#[test]
fn touch_batches_are_capped_at_the_device_size() {
    let mut m = InputModel::new(PenBackendKind::VMulti);
    let many: Vec<TouchPoint> = (0..12)
        .map(|id| TouchPoint {
            id,
            x: 0,
            y: 0,
            state: TouchState::Update,
        })
        .collect();
    match m.touch(&many).as_slice() {
        [OsAction::SyntheticTouch(f)] => assert_eq!(f.len(), MAX_TOUCH_CONTACTS),
        other => panic!("expected one touch batch, got {other:?}"),
    }
}

// ------------------------------------------------- bug reproductions

/// Issue #49 ("held indefinitely"): the session ends — USB unplugged, app
/// paused, tablet asleep — while a barrel button is held. Whatever the
/// binding pressed must be released, otherwise Windows keeps Ctrl / the
/// middle button down until the user physically presses it again.
#[test]
fn issue49_session_end_releases_held_bindings() {
    for binding in [
        Binding::Shortcut {
            keys: vec![VK_CONTROL],
            mode: TriggerMode::Hold,
        },
        Binding::Mouse {
            button: MouseButtonKind::Middle,
            mode: TriggerMode::Hold,
        },
    ] {
        let rec = RecordingSink::new();
        let mut inj = InputInjector::with_sink(PenBackendKind::VMulti, Box::new(rec.clone()));
        inj.set_pen_profile(profile(binding.clone(), Binding::None, Binding::None));
        inj.inject_pen(&hover(1, 1, 0)).unwrap();
        inj.inject_pen(&down(1, 1, 1)).unwrap();
        drop(inj); // session teardown
        assert_eq!(
            still_held(&rec.actions()),
            Vec::<String>::new(),
            "binding {binding:?} left held after session end"
        );
    }
}

/// Issue #49: the pen leaves proximity while the button is still held
/// (Android keeps the button bit on HOVER_EXIT, or the user lets go of the
/// button only after lifting the pen away). Nothing more arrives until the
/// pen comes back, so the middle button stays down the whole time.
#[test]
fn issue49_leaving_proximity_releases_held_bindings() {
    let mut m = model_with_real_leave(
        PenBackendKind::VMulti,
        profile(
            Binding::Mouse {
                button: MouseButtonKind::Middle,
                mode: TriggerMode::Hold,
            },
            Binding::Shortcut {
                keys: vec![VK_SPACE],
                mode: TriggerMode::Hold,
            },
            Binding::None,
        ),
    );
    let a = run(
        &mut m,
        &[hover(0, 0, 0), hover(0, 0, 0b11), leave(0, 0, 0b11)],
    );
    assert_eq!(still_held(&a), Vec::<String>::new());
    // Coming back with the button still pressed presses it again.
    let b = run(&mut m, &[hover(0, 0, 0b01)]);
    assert_eq!(
        still_held(&[a, b].concat()),
        vec!["mouse:Middle".to_string()]
    );
}

/// A sink error (e.g. `SendInput` blocked by UIPI while an elevated window
/// is focused) used to abort the batch before `last_pen_buttons` was
/// updated: the next sample re-sent the press, and a failed release was
/// never retried. State must advance regardless of delivery.
#[test]
fn sink_failure_does_not_desync_button_state() {
    struct FailFirstMouse {
        failed: bool,
        log: RecordingSink,
    }
    impl InputSink for FailFirstMouse {
        fn apply(&mut self, a: &OsAction) -> crate::error::EngineResult<()> {
            if matches!(a, OsAction::MouseButton { .. }) && !self.failed {
                self.failed = true;
                return Err(EngineError::Win32(windows::core::Error::empty()));
            }
            self.log.apply(a)
        }
    }
    let log = RecordingSink::new();
    let mut inj = InputInjector::with_sink(
        PenBackendKind::VMulti,
        Box::new(FailFirstMouse {
            failed: false,
            log: log.clone(),
        }),
    );
    inj.set_pen_profile(profile(
        Binding::Mouse {
            button: MouseButtonKind::Right,
            mode: TriggerMode::Hold,
        },
        Binding::None,
        Binding::None,
    ));
    assert!(inj.inject_pen(&hover(0, 0, 1)).is_err());
    inj.inject_pen(&hover(1, 0, 1)).unwrap();
    inj.inject_pen(&hover(2, 0, 0)).unwrap();
    let downs = log
        .actions()
        .iter()
        .filter(|a| matches!(a, OsAction::MouseButton { down: true, .. }))
        .count();
    assert_eq!(downs, 0, "press must not be re-sent on the next sample");
    // The pen frames after the failed click still went out.
    assert_eq!(
        log.actions()
            .iter()
            .filter(|a| matches!(a, OsAction::VMultiPen(_)))
            .count(),
        3
    );
}

/// Synthetic-pointer path: an eraser toggle while in range emits a flush
/// frame that takes the pointer out of range (UP, no INRANGE). The real
/// frame right after it must therefore re-introduce the pointer (NEW, and
/// DOWN if in contact). Computing its flags from the pre-flush state sent an
/// UPDATE for a pointer Windows had just retired, so the pen went dead
/// until it physically left proximity.
#[test]
fn eraser_flush_reintroduces_pointer() {
    let mut m = model_with(
        PenBackendKind::SyntheticPointer,
        profile(Binding::EraserToggle, Binding::None, Binding::None),
    );
    run(&mut m, &[hover(0, 0, 0), down(0, 0, 0)]);
    let f = pen_frames(&m.pen(&moved(1, 1, 1))); // hold eraser mid-stroke
    assert_eq!(f.len(), 2, "flush + real frame");
    assert!(!has(f[0].flags, POINTER_FLAG_INRANGE) && !f[0].inverted);
    assert!(f[1].inverted);
    assert!(
        has(f[1].flags, POINTER_FLAG_NEW) && has(f[1].flags, POINTER_FLAG_DOWN),
        "frame after flush has flags {:#x}",
        f[1].flags.0
    );
}

#[test]
fn release_all_lifts_pen_and_touch() {
    let mut m = model_with(
        PenBackendKind::SyntheticPointer,
        profile(
            Binding::Shortcut {
                keys: vec![VK_CONTROL],
                mode: TriggerMode::Hold,
            },
            Binding::None,
            Binding::None,
        ),
    );
    let mut log = run(&mut m, &[hover(0, 0, 0), down(3, 4, 1)]);
    log.extend(m.touch(&[TouchPoint {
        id: 7,
        x: 0,
        y: 0,
        state: TouchState::Update,
    }]));
    let r = m.release_all();
    log.extend(r.clone());
    assert_eq!(still_held(&log), Vec::<String>::new());
    let last_pen = pen_frames(&r).pop().expect("pen leave frame");
    assert!(!has(last_pen.flags, POINTER_FLAG_INRANGE));
    assert!(r
        .iter()
        .any(|a| matches!(a, OsAction::SyntheticTouch(f) if f.iter().all(|t| has(t.flags, POINTER_FLAG_UP)))));
    assert!(!m.pen_in_range() && !m.pen_in_contact());
    assert!(m.release_all().is_empty(), "idempotent");
}

/// Version-0 Android clients send `leave` before every touch-down. With a
/// barrel button held across that, releasing on leave would re-fire tap /
/// chord / eraser-toggle bindings on every stroke, so for them the old
/// behaviour (buttons follow the wire bits) is kept.
#[test]
fn old_client_leave_before_down_does_not_refire_bindings() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(
            Binding::None,
            Binding::None,
            Binding::Shortcut {
                keys: vec![VK_E],
                mode: TriggerMode::Tap,
            },
        ),
    );
    let a = run(
        &mut m,
        &[
            hover(0, 0, 0b100),
            leave(0, 0, 0b100), // HOVER_EXIT right before DOWN
            down(0, 0, 0b100),
            up(0, 0, 0b100),
            leave(0, 0, 0b100),
            down(1, 1, 0b100),
        ],
    );
    assert_eq!(input_actions(&a), vec![key(VK_E, true), key(VK_E, false)]);
}

/// A rejected pointer frame (secure desktop, UAC prompt) must not advance
/// the pointer lifecycle: the next sample has to re-introduce the pointer
/// with NEW / DOWN instead of an UPDATE Windows never heard about.
#[test]
fn rejected_pen_frame_is_retried_as_new_pointer() {
    struct RejectFirstPen {
        rejected: bool,
        log: RecordingSink,
    }
    impl InputSink for RejectFirstPen {
        fn apply(&mut self, a: &OsAction) -> crate::error::EngineResult<()> {
            if matches!(a, OsAction::SyntheticPen(_)) && !self.rejected {
                self.rejected = true;
                return Err(EngineError::Win32(windows::core::Error::empty()));
            }
            self.log.apply(a)
        }
    }
    let log = RecordingSink::new();
    let mut inj = InputInjector::with_sink(
        PenBackendKind::SyntheticPointer,
        Box::new(RejectFirstPen {
            rejected: false,
            log: log.clone(),
        }),
    );
    assert!(inj.inject_pen(&down(0, 0, 0)).is_err());
    inj.inject_pen(&moved(1, 1, 0)).unwrap();
    let f = pen_frames(&log.actions());
    assert_eq!(f.len(), 1);
    assert!(
        has(f[0].flags, POINTER_FLAG_NEW) && has(f[0].flags, POINTER_FLAG_DOWN),
        "flags {:#x}",
        f[0].flags.0
    );
}

/// VMulti going away mid-session (driver disabled) moves the pen to the
/// synthetic pointer; the sample that failed is delivered there, as a new
/// pointer.
#[test]
fn a_lost_vmulti_falls_back_to_the_synthetic_pen() {
    struct NoVMulti(RecordingSink);
    impl InputSink for NoVMulti {
        fn apply(&mut self, a: &OsAction) -> crate::error::EngineResult<()> {
            if matches!(a, OsAction::VMultiPen(_)) {
                return Err(EngineError::Win32(windows::core::Error::empty()));
            }
            self.0.apply(a)
        }
        fn pen_backend(&self) -> Option<PenBackendKind> {
            Some(PenBackendKind::SyntheticPointer)
        }
    }
    let log = RecordingSink::new();
    let mut inj = InputInjector::with_sink(PenBackendKind::VMulti, Box::new(NoVMulti(log.clone())));
    inj.inject_pen(&down(5, 5, 0)).unwrap();
    assert_eq!(inj.pen_backend(), PenBackendKind::SyntheticPointer);
    let f = pen_frames(&log.actions());
    assert_eq!(f.len(), 1);
    assert!(has(f[0].flags, POINTER_FLAG_NEW) && has(f[0].flags, POINTER_FLAG_DOWN));
}

#[test]
fn rejected_touch_batch_is_retried_as_down() {
    struct RejectFirstTouch(bool, RecordingSink);
    impl InputSink for RejectFirstTouch {
        fn apply(&mut self, a: &OsAction) -> crate::error::EngineResult<()> {
            if matches!(a, OsAction::SyntheticTouch(_)) && !self.0 {
                self.0 = true;
                return Err(EngineError::Win32(windows::core::Error::empty()));
            }
            self.1.apply(a)
        }
    }
    let log = RecordingSink::new();
    let mut inj = InputInjector::with_sink(
        PenBackendKind::VMulti,
        Box::new(RejectFirstTouch(false, log.clone())),
    );
    let tp = |x| TouchPoint {
        id: 3,
        x,
        y: 0,
        state: TouchState::Update,
    };
    assert!(inj.inject_touch(&[tp(0)]).is_err());
    inj.inject_touch(&[tp(1)]).unwrap();
    match log.actions().as_slice() {
        [OsAction::SyntheticTouch(f)] => assert!(has(f[0].flags, POINTER_FLAG_DOWN)),
        other => panic!("{other:?}"),
    }
}

/// Hold-to-erase on VMulti: holding the barrel button advertises `inverted`
/// on hover so Windows shows the eraser cursor, but `eraser` (physical
/// eraser contact) is asserted only when the tip touches the screen, and
/// releasing the button immediately returns to normal mode.
#[test]
fn vmulti_hold_to_erase_only_erases_on_tip_contact() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(Binding::EraserToggle, Binding::None, Binding::None),
    );

    // 1. Hover with barrel_1 held: inverted only, no eraser or tip contact.
    let r = vmulti_reports(&m.pen(&hover(0, 0, 1)));
    assert_eq!(r.len(), 1);
    assert!(r[0].in_range && r[0].inverted);
    assert!(!r[0].eraser && !r[0].tip_down);
    assert_eq!(r[0].pressure, 0);

    // 2. Tip touches down and moves while held: erases with pressure, tip_down stays false.
    let r = vmulti_reports(&run(&mut m, &[down(1, 1, 1), moved(2, 2, 1)]));
    assert_eq!(r.len(), 2);
    for frame in r {
        assert!(frame.in_range && frame.inverted && frame.eraser);
        assert!(!frame.tip_down);
        assert!(frame.pressure > 0);
    }

    // 3. Tip lifts back to hover while button stays held: stops erasing immediately.
    let r = vmulti_reports(&m.pen(&up(2, 2, 1)));
    assert_eq!(r.len(), 1);
    assert!(r[0].in_range && r[0].inverted);
    assert!(!r[0].eraser && !r[0].tip_down);
    assert_eq!(r[0].pressure, 0);

    // 4. Button released while hovering: flushes proximity and returns to normal hover.
    let r = vmulti_reports(&m.pen(&hover(3, 3, 0)));
    assert_eq!(r.len(), 2);
    assert!(!r[0].in_range && !r[0].inverted && !r[0].eraser && !r[0].tip_down);
    assert!(r[1].in_range && !r[1].inverted && !r[1].eraser && !r[1].tip_down);
}

/// Pressing or releasing the eraser button mid-stroke on VMulti emits a
/// contact-up hover transition before switching between `tip_down` and `eraser`.
#[test]
fn vmulti_mid_stroke_eraser_press_and_release_emit_hover_transition() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(Binding::EraserToggle, Binding::None, Binding::None),
    );

    // Begin a normal drawing stroke.
    let draw = vmulti_reports(&run(&mut m, &[hover(0, 0, 0), down(1, 1, 0)]));
    assert!(draw[1].tip_down && !draw[1].eraser && !draw[1].inverted);

    // Press barrel_1 while tip stays down: proximity flush, hover re-entry, then active eraser.
    let to_erase = vmulti_reports(&m.pen(&moved(2, 2, 1)));
    assert_eq!(to_erase.len(), 3);
    assert!(
        !to_erase[0].in_range
            && !to_erase[0].tip_down
            && !to_erase[0].eraser
            && !to_erase[0].inverted
    );
    assert_eq!(to_erase[0].pressure, 0);
    assert!(
        to_erase[1].in_range
            && !to_erase[1].tip_down
            && !to_erase[1].eraser
            && to_erase[1].inverted
    );
    assert_eq!(to_erase[1].pressure, 0);
    assert!(
        to_erase[2].in_range && !to_erase[2].tip_down && to_erase[2].eraser && to_erase[2].inverted
    );
    assert!(to_erase[2].pressure > 0);

    // Release barrel_1 while tip stays down: proximity flush, hover re-entry, then normal tip.
    let to_draw = vmulti_reports(&m.pen(&moved(3, 3, 0)));
    assert_eq!(to_draw.len(), 3);
    assert!(
        !to_draw[0].in_range && !to_draw[0].tip_down && !to_draw[0].eraser && !to_draw[0].inverted
    );
    assert_eq!(to_draw[0].pressure, 0);
    assert!(
        to_draw[1].in_range && !to_draw[1].tip_down && !to_draw[1].eraser && !to_draw[1].inverted
    );
    assert_eq!(to_draw[1].pressure, 0);
    assert!(
        to_draw[2].in_range && to_draw[2].tip_down && !to_draw[2].eraser && !to_draw[2].inverted
    );
    assert!(to_draw[2].pressure > 0);
}

/// Synthetic-pointer path: holding the eraser button sets `inverted`, gates
/// `INCONTACT` on actual tip contact, and clears `inverted` on release.
#[test]
fn synthetic_pointer_hold_to_erase_clears_on_release() {
    let mut m = model_with(
        PenBackendKind::SyntheticPointer,
        profile(Binding::EraserToggle, Binding::None, Binding::None),
    );

    let f = pen_frames(&m.pen(&hover(0, 0, 1)));
    assert_eq!(f.len(), 1);
    assert!(f[0].inverted);
    assert!(has(f[0].flags, POINTER_FLAG_INRANGE) && !has(f[0].flags, POINTER_FLAG_INCONTACT));

    let f = pen_frames(&m.pen(&down(1, 1, 1)));
    assert_eq!(f.len(), 1);
    assert!(f[0].inverted && has(f[0].flags, POINTER_FLAG_INCONTACT));

    let f = pen_frames(&m.pen(&up(1, 1, 1)));
    assert_eq!(f.len(), 1);
    assert!(f[0].inverted && !has(f[0].flags, POINTER_FLAG_INCONTACT));

    // Releasing the button while in range emits a flush frame for the old
    // inverted pointer followed by a new non-inverted hover frame.
    let f = pen_frames(&m.pen(&hover(2, 2, 0)));
    assert_eq!(f.len(), 2);
    assert!(!has(f[0].flags, POINTER_FLAG_INRANGE) && f[0].inverted);
    assert!(has(f[1].flags, POINTER_FLAG_NEW) && !f[1].inverted);
}

#[test]
fn leaving_proximity_clears_held_eraser() {
    let mut m = model_with_real_leave(
        PenBackendKind::VMulti,
        profile(Binding::EraserToggle, Binding::None, Binding::None),
    );

    let r = vmulti_reports(&run(&mut m, &[hover(0, 0, 1), leave(0, 0, 1)]));
    let last = r.last().unwrap();
    assert!(!last.in_range && !last.inverted && !last.eraser && !last.tip_down && !last.barrel);

    // Re-entering proximity without the button starts clean (held eraser cleared).
    let reentry = vmulti_reports(&m.pen(&hover(0, 0, 0)));
    assert_eq!(reentry.len(), 1);
    assert!(
        reentry[0].in_range
            && !reentry[0].inverted
            && !reentry[0].eraser
            && !reentry[0].tip_down
    );
}

/// Windows Ink Barrel Switch (HID Usage 0x44): asserted while held in range
/// during both hover and tip contact, without emitting legacy SendInput
/// mouse/key actions, and cleared on release or proximity exit.
#[test]
fn vmulti_barrel_binding_asserts_hid_barrel_on_hover_and_contact() {
    let mut m = model_with_real_leave(
        PenBackendKind::VMulti,
        profile(Binding::Barrel, Binding::EraserToggle, Binding::None),
    );

    // 1. Hover with barrel_1 held: barrel=true, no tip/eraser/invert, no SendInput actions.
    let actions = m.pen(&hover(10, 10, 0b01));
    assert!(input_actions(&actions).is_empty());
    let r = vmulti_reports(&actions);
    assert_eq!(r.len(), 1);
    assert!(r[0].in_range && r[0].barrel);
    assert!(!r[0].tip_down && !r[0].eraser && !r[0].inverted);

    // 2. Tip contact with barrel_1 still held: both tip_down and barrel are set.
    let r = vmulti_reports(&run(&mut m, &[down(11, 11, 0b01), moved(12, 12, 0b01)]));
    assert_eq!(r.len(), 2);
    for frame in r {
        assert!(frame.in_range && frame.tip_down && frame.barrel);
        assert!(!frame.eraser && !frame.inverted);
    }

    // 3. Releasing barrel_1 while still drawing clears barrel immediately.
    let r = vmulti_reports(&m.pen(&moved(13, 13, 0)));
    assert_eq!(r.len(), 1);
    assert!(r[0].tip_down && !r[0].barrel);

    // 4. Barrel switch is suppressed when inverted/erasing is active.
    let r = vmulti_reports(&m.pen(&hover(14, 14, 0b11)));
    assert_eq!(r.len(), 2);
    assert!(!r[0].in_range && !r[0].inverted && !r[0].barrel);
    assert!(r[1].in_range && r[1].inverted && !r[1].barrel);

    // 5. Leaving proximity clears barrel.
    let r = vmulti_reports(&run(&mut m, &[hover(14, 14, 0b01), leave(14, 14, 0b01)]));
    let last = r.last().unwrap();
    assert!(!last.in_range && !last.barrel);
}

#[test]
fn synthetic_pointer_barrel_binding_sets_second_button_flag() {
    let mut m = model_with(
        PenBackendKind::SyntheticPointer,
        profile(Binding::Barrel, Binding::None, Binding::None),
    );

    let f = pen_frames(&m.pen(&hover(0, 0, 1)));
    assert_eq!(f.len(), 1);
    assert!(has(f[0].flags, POINTER_FLAG_SECONDBUTTON));
    assert!(!has(f[0].flags, POINTER_FLAG_INCONTACT));

    let f = pen_frames(&m.pen(&down(1, 1, 1)));
    assert_eq!(f.len(), 1);
    assert!(has(
        f[0].flags,
        POINTER_FLAG_SECONDBUTTON | POINTER_FLAG_INCONTACT
    ));

    let f = pen_frames(&m.pen(&hover(2, 2, 0)));
    assert_eq!(f.len(), 1);
    assert!(!has(f[0].flags, POINTER_FLAG_SECONDBUTTON));
}

/// Pressing or releasing `EraserToggle` while already hovering on VMulti emits
/// an out-of-range flush frame before re-entering proximity with the new
/// `inverted` state so Windows Ink switches the cursor during hover.
#[test]
fn vmulti_hover_eraser_toggle_emits_proximity_flush_on_press_and_release() {
    let mut m = model_with(
        PenBackendKind::VMulti,
        profile(Binding::EraserToggle, Binding::None, Binding::None),
    );

    // 1. Enter proximity in normal hover.
    let r = vmulti_reports(&m.pen(&hover(0, 0, 0)));
    assert_eq!(r.len(), 1);
    assert!(r[0].in_range && !r[0].inverted && !r[0].eraser && !r[0].tip_down);

    // 2. Hold eraser button while hovering: flushes old normal hover, then re-enters inverted.
    let r = vmulti_reports(&m.pen(&hover(1, 1, 1)));
    assert_eq!(r.len(), 2);
    assert!(!r[0].in_range && !r[0].inverted && !r[0].eraser && !r[0].tip_down);
    assert!(r[1].in_range && r[1].inverted && !r[1].eraser && !r[1].tip_down);

    // 3. Touch down while holding: transitions directly to active eraser contact (no extra flush).
    let r = vmulti_reports(&m.pen(&down(2, 2, 1)));
    assert_eq!(r.len(), 1);
    assert!(r[0].in_range && r[0].inverted && r[0].eraser && !r[0].tip_down);
    assert!(r[0].pressure > 0);

    // 4. Lift back to hover while still holding: stays inverted without contact.
    let r = vmulti_reports(&m.pen(&up(2, 2, 1)));
    assert_eq!(r.len(), 1);
    assert!(r[0].in_range && r[0].inverted && !r[0].eraser && !r[0].tip_down);

    // 5. Release eraser button while hovering: flushes inverted hover, then re-enters normal.
    let r = vmulti_reports(&m.pen(&hover(3, 3, 0)));
    assert_eq!(r.len(), 2);
    assert!(!r[0].in_range && !r[0].inverted && !r[0].eraser && !r[0].tip_down);
    assert!(r[1].in_range && !r[1].inverted && !r[1].eraser && !r[1].tip_down);
}

// ------------------------------------------------- pressure curve

#[test]
fn vmulti_pressure_curve_remaps_soft_and_firm_pressure() {
    let mut m = InputModel::new(PenBackendKind::VMulti);

    let r_lin = vmulti_reports(&m.pen(&down(10, 10, 0)));
    assert_eq!(r_lin.len(), 1);
    assert!(r_lin[0].tip_down);
    assert_eq!(r_lin[0].pressure, (0.5_f32 * 16383.0).round() as u16);

    let soft = PressureCurve::soft();
    m.set_pressure_curve(soft);
    let r_soft = vmulti_reports(&m.pen(&moved(11, 11, 0)));
    assert_eq!(r_soft.len(), 1);
    assert_eq!(
        r_soft[0].pressure,
        (soft.eval(0.5) * 16383.0).round() as u16
    );
    assert!(r_soft[0].pressure > r_lin[0].pressure);

    let firm = PressureCurve::firm();
    m.set_pressure_curve(firm);
    let r_firm = vmulti_reports(&m.pen(&moved(12, 12, 0)));
    assert_eq!(r_firm.len(), 1);
    assert_eq!(
        r_firm[0].pressure,
        (firm.eval(0.5) * 16383.0).round() as u16
    );
    assert!(r_firm[0].pressure < r_lin[0].pressure);
}

#[test]
fn synthetic_pointer_pressure_curve_scales_output_range() {
    let mut m = InputModel::new(PenBackendKind::SyntheticPointer);
    let curve = PressureCurve::new(0.25, 0.25, 0.75, 0.75, 0.0, 1.0, 0.25, 0.75);
    m.set_pressure_curve(curve);

    let f_full = pen_frames(&m.pen(&sample(1, 10, 10, 1.0, 0)));
    assert_eq!(f_full.len(), 1);
    assert!(has(
        f_full[0].flags,
        POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN
    ));
    assert_eq!(f_full[0].pressure, (0.75_f32 * 1024.0).round() as u32);

    let f_mid = pen_frames(&m.pen(&sample(2, 11, 11, 0.5, 0)));
    assert_eq!(f_mid.len(), 1);
    assert!(has(f_mid[0].flags, POINTER_FLAG_INCONTACT));
    assert_eq!(f_mid[0].pressure, (0.50_f32 * 1024.0).round() as u32);
}

#[test]
fn input_deadzone_suppresses_contact_into_hover_on_both_backends() {
    let curve = PressureCurve::new(0.25, 0.25, 0.75, 0.75, 0.20, 0.80, 0.0, 1.0);

    // VMulti backend
    let mut vm = InputModel::new(PenBackendKind::VMulti);
    vm.set_pressure_curve(curve);

    let r1 = vmulti_reports(&vm.pen(&sample(1, 10, 10, 0.15, 0)));
    assert_eq!(r1.len(), 1);
    assert!(r1[0].in_range && !r1[0].tip_down && r1[0].pressure == 0);
    assert!(!vm.pen_in_contact());

    let r2 = vmulti_reports(&vm.pen(&sample(2, 11, 11, 0.50, 0)));
    assert_eq!(r2.len(), 1);
    assert!(r2[0].in_range && r2[0].tip_down);
    assert_eq!(r2[0].pressure, (curve.eval(0.50) * 16383.0).round() as u16);
    assert!(vm.pen_in_contact());

    let r3 = vmulti_reports(&vm.pen(&sample(2, 12, 12, 0.10, 0)));
    assert_eq!(r3.len(), 1);
    assert!(r3[0].in_range && !r3[0].tip_down && r3[0].pressure == 0);
    assert!(!vm.pen_in_contact());

    // SyntheticPointer backend
    let mut sp = InputModel::new(PenBackendKind::SyntheticPointer);
    sp.set_pressure_curve(curve);

    let f1 = pen_frames(&sp.pen(&sample(1, 10, 10, 0.15, 0)));
    assert_eq!(f1.len(), 1);
    assert!(has(f1[0].flags, POINTER_FLAG_INRANGE | POINTER_FLAG_NEW));
    assert!(!has(f1[0].flags, POINTER_FLAG_INCONTACT));
    assert_eq!(f1[0].pressure, 0);
    assert!(!sp.pen_in_contact());

    let f2 = pen_frames(&sp.pen(&sample(2, 11, 11, 0.50, 0)));
    assert_eq!(f2.len(), 1);
    assert!(has(f2[0].flags, POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN));
    assert_eq!(f2[0].pressure, (curve.eval(0.50) * 1024.0).round() as u32);
    assert!(sp.pen_in_contact());

    let f3 = pen_frames(&sp.pen(&sample(2, 12, 12, 0.10, 0)));
    assert_eq!(f3.len(), 1);
    assert!(has(f3[0].flags, POINTER_FLAG_UP));
    assert!(!has(f3[0].flags, POINTER_FLAG_INCONTACT));
    assert_eq!(f3[0].pressure, 0);
    assert!(!sp.pen_in_contact());
}

#[test]
fn input_injector_set_pressure_curve_updates_mid_stroke() {
    let sink = RecordingSink::new();
    let mut inj = InputInjector::with_sink(PenBackendKind::VMulti, Box::new(sink.clone()));

    inj.inject_pen(&down(10, 10, 0)).unwrap();
    let before = vmulti_reports(&sink.take());
    assert_eq!(before.len(), 1);
    assert!(before[0].tip_down);

    let soft = PressureCurve::soft();
    inj.set_pressure_curve(soft);
    inj.inject_pen(&moved(11, 11, 0)).unwrap();
    let after = vmulti_reports(&sink.take());
    assert_eq!(after.len(), 1);
    assert!(after[0].in_range && after[0].tip_down);
    assert_eq!(after[0].pressure, (soft.eval(0.5) * 16383.0).round() as u16);
    assert!(after[0].pressure > before[0].pressure);
}

#[test]
fn tilt_sensitivity_scales_and_clamps_tilt_on_both_backends() {
    let p = PenButtonProfile {
        tilt_sensitivity: 2.0,
        ..Default::default()
    };

    let mut s = hover(100, 100, 0);
    s.tilt_x_deg = 30;
    s.tilt_y_deg = -60;

    // VMulti backend: 30 * 2.0 = 60, -60 * 2.0 = -120 -> clamped to -90
    let mut vm = model_with(PenBackendKind::VMulti, p.clone());
    let vr = vmulti_reports(&vm.pen(&s));
    assert_eq!(vr.len(), 1);
    assert_eq!(vr[0].tilt_x_deg, 60);
    assert_eq!(vr[0].tilt_y_deg, -90);

    // SyntheticPointer backend
    let mut sp = model_with(PenBackendKind::SyntheticPointer, p);
    let sf = pen_frames(&sp.pen(&s));
    assert_eq!(sf.len(), 1);
    assert_eq!(sf[0].tilt_x, 60);
    assert_eq!(sf[0].tilt_y, -90);
}

#[test]
fn mouse_tap_and_xbuttons_dispatch_cleanly() {
    let p = profile(
        Binding::Mouse {
            button: MouseButtonKind::X1,
            mode: TriggerMode::Tap,
        },
        Binding::Mouse {
            button: MouseButtonKind::X2,
            mode: TriggerMode::Hold,
        },
        Binding::Macro(vec![
            MacroStep::KeyTap(vec![VK_CONTROL, VK_E]),
            MacroStep::DelayMs(25),
        ]),
    );
    let mut m = model_with(PenBackendKind::VMulti, p);

    // Press barrel 1 (X1 tap): moves mouse, presses & releases X1 immediately
    let a1 = m.pen(&hover(40, 50, 1));
    assert_eq!(
        input_actions(&a1),
        vec![
            OsAction::MouseMove { x: 40, y: 50 },
            mbtn(MouseButtonKind::X1, true),
            mbtn(MouseButtonKind::X1, false),
        ]
    );
    // Releasing barrel 1 does not emit a duplicate mouse up
    assert!(input_actions(&m.pen(&hover(40, 50, 0))).is_empty());

    // Press barrel 2 (X2 hold): presses X2 down, releases on button up
    let a2 = m.pen(&hover(60, 70, 2));
    assert_eq!(
        input_actions(&a2),
        vec![
            OsAction::MouseMove { x: 60, y: 70 },
            mbtn(MouseButtonKind::X2, true),
        ]
    );
    let a3 = m.pen(&hover(65, 75, 0));
    assert_eq!(
        input_actions(&a3),
        vec![
            OsAction::MouseMove { x: 65, y: 75 },
            mbtn(MouseButtonKind::X2, false),
        ]
    );

    // Press tertiary (Macro): emits RunMacro once on press
    let a4 = m.pen(&hover(65, 75, 4));
    assert!(a4
        .iter()
        .any(|a| matches!(a, OsAction::RunMacro(steps) if steps.len() == 2)));
}
