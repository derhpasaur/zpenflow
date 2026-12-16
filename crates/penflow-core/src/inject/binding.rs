//! Pen-button binding model (OTD-inspired, design.md §6.6).
//!
//! A `Binding` is "what to do when this pen button changes state". The
//! predecessor hardcoded `Ctrl/Shift/E` in `pen_injector.py`; here that is
//! the **default profile**, and the GUI's bindings replace it per session.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_ADD, VK_APPS, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DECIMAL, VK_DELETE,
    VK_DIVIDE, VK_DOWN, VK_E, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NUMLOCK, VK_NUMPAD0, VK_OEM_1,
    VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS,
    VK_OEM_PERIOD, VK_OEM_PLUS, VK_PAUSE, VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
};

/// Maximum number of steps executed from a single `Binding::Macro`.
pub const MAX_MACRO_STEPS: usize = 64;

/// Maximum per-step sleep duration (`MacroStep::DelayMs`) in milliseconds.
pub const MAX_MACRO_DELAY_MS: u32 = 5_000;

/// How a key shortcut or mouse button binding behaves across press/release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerMode {
    /// Press in order on button down and immediately release in reverse order.
    Tap,
    /// Press in order on button down; release in reverse order on button up,
    /// proximity leave, profile change, or session teardown.
    Hold,
}

/// Which physical mouse button a `Binding::Mouse` synthesises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButtonKind {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// One atomic step inside a run-to-completion [`Binding::Macro`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacroStep {
    /// Press all keys in order, then release in reverse order.
    KeyTap(Vec<VIRTUAL_KEY>),
    /// Send a single key-down event.
    KeyDown(VIRTUAL_KEY),
    /// Send a single key-up event.
    KeyUp(VIRTUAL_KEY),
    /// Click (down + up) a mouse button at the current cursor position.
    MouseTap(MouseButtonKind),
    /// Press and hold a mouse button.
    MouseDown(MouseButtonKind),
    /// Release a mouse button.
    MouseUp(MouseButtonKind),
    /// Sleep for the given milliseconds (clamped to [`MAX_MACRO_DELAY_MS`]).
    DelayMs(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    /// No-op. Useful as a "disabled" slot in a profile.
    None,
    /// Single key or multi-key chord dispatched in `Tap` or `Hold` mode.
    /// Keys press in order and release in reverse order (so `Ctrl+Shift`
    /// releases Shift before Ctrl).
    Shortcut {
        keys: Vec<VIRTUAL_KEY>,
        mode: TriggerMode,
    },
    /// Synthetic mouse button dispatched in `Tap` or `Hold` mode.
    /// HANDOFF §2.3 #4 cautions that mouse-button presses get filtered by
    /// Windows Ink **during ongoing pen contact** — keep this for off-stroke
    /// hover use; for in-stroke modifiers prefer `Shortcut`.
    Mouse {
        button: MouseButtonKind,
        mode: TriggerMode,
    },
    /// Finite action sequence triggered on rising edge and executed to
    /// completion on a detached host worker thread.
    Macro(Vec<MacroStep>),
    /// Assert Windows Ink eraser mode while held and in range (`Invert`
    /// while hovering; `Invert` + `Eraser` on contact).
    EraserToggle,
    /// Assert the native Windows Ink HID Barrel Switch (`Usage 0x44` /
    /// `POINTER_FLAG_SECONDBUTTON`) while held and in range. Unlike
    /// `Mouse { button: Right, .. }`, Windows Ink preserves this state during
    /// active pen contact (e.g. barrel-drag lasso select).
    Barrel,
}

/// Bindings for one pen's three buttons + the contact threshold.
///
/// Slot mapping on the MovinkPad Pro 14 (HANDOFF §2.1):
///   - `barrel_1` ↔ `MotionEvent.BUTTON_STYLUS_PRIMARY`
///   - `barrel_2` ↔ `MotionEvent.BUTTON_STYLUS_SECONDARY`
///   - `tertiary` ↔ `MotionEvent.BUTTON_TERTIARY` (the third stylus button —
///     does NOT chord like Wacom Pro Pen 3, despite the docs)
#[derive(Clone, Debug, PartialEq)]
pub struct PenButtonProfile {
    pub barrel_1: Binding,
    pub barrel_2: Binding,
    pub tertiary: Binding,
    /// Pressure must exceed this fraction [0, 1] before we treat the pen as
    /// "in contact" (HANDOFF §1.5 — OTD pattern). Default 0 means any
    /// non-zero pressure registers, matching the predecessor's behaviour.
    pub tip_threshold: f32,
    /// Multiplier applied to incoming pen tilt angles (degrees) before
    /// clamping to `[-90, 90]`. Default `1.0` forwards tablet tilt 1:1;
    /// values up to `2.5` let styluses with smaller physical tilt cones
    /// reach the full 90° brush tilt range on Windows.
    pub tilt_sensitivity: f32,
}

impl Default for PenButtonProfile {
    /// Predecessor-compatible default: barrel-1 holds Ctrl, barrel-2 holds
    /// Shift, tertiary taps 'E' (Krita's eraser-toggle shortcut).
    fn default() -> Self {
        Self {
            barrel_1: Binding::Shortcut {
                keys: vec![VK_CONTROL],
                mode: TriggerMode::Hold,
            },
            barrel_2: Binding::Shortcut {
                keys: vec![VK_SHIFT],
                mode: TriggerMode::Hold,
            },
            tertiary: Binding::Shortcut {
                keys: vec![VK_E],
                mode: TriggerMode::Tap,
            },
            tip_threshold: 0.0,
            tilt_sensitivity: 1.0,
        }
    }
}

impl PenButtonProfile {
    /// Returns a profile that matches the predecessor's exact behaviour
    /// including the `E`-tap for the third button. Provided for users who
    /// want bit-for-bit compatibility while migrating from the old build.
    pub fn predecessor_compat() -> Self {
        Self::default()
    }
}

/// Parse a `+`-separated key combo like "Ctrl+Shift+E" into ordered VKs.
/// Returns `None` if any token fails to resolve. Empty input → `Some(vec![])`
/// — caller should treat that the same as an unrecognised binding.
pub fn key_combo(spec: &str) -> Option<Vec<VIRTUAL_KEY>> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for tok in trimmed.split('+') {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        out.push(key_from_name(t)?);
    }
    Some(out)
}

/// Map one key name (modifier, punctuation, numpad, JS `KeyboardEvent.code`,
/// or single character) to a Win32 `VIRTUAL_KEY`. Case-insensitive.
pub fn key_from_name(name: &str) -> Option<VIRTUAL_KEY> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Single-character punctuation and alphanumeric symbols before uppercasing.
    if trimmed.len() == 1 {
        let ch = trimmed.chars().next()?;
        return match ch {
            'a'..='z' | 'A'..='Z' => Some(VIRTUAL_KEY(u16::from(ch.to_ascii_uppercase() as u8))),
            '0'..='9' => Some(VIRTUAL_KEY(u16::from(ch as u8))),
            ' ' => Some(VK_SPACE),
            '[' => Some(VK_OEM_4),
            ']' => Some(VK_OEM_6),
            '-' => Some(VK_OEM_MINUS),
            '=' => Some(VK_OEM_PLUS),
            ',' => Some(VK_OEM_COMMA),
            '.' => Some(VK_OEM_PERIOD),
            '/' => Some(VK_OEM_2),
            ';' => Some(VK_OEM_1),
            '\'' => Some(VK_OEM_7),
            '\\' => Some(VK_OEM_5),
            '`' => Some(VK_OEM_3),
            _ => None,
        };
    }

    let upper = trimmed.to_ascii_uppercase();

    // JS KeyboardEvent.code prefixes: KeyA..KeyZ, Digit0..Digit9, Numpad0..Numpad9.
    if let Some(rest) = upper.strip_prefix("KEY") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_uppercase() {
            return Some(VIRTUAL_KEY(u16::from(rest.as_bytes()[0])));
        }
    }
    if let Some(rest) = upper.strip_prefix("DIGIT") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit() {
            return Some(VIRTUAL_KEY(u16::from(rest.as_bytes()[0])));
        }
    }
    if let Some(rest) = upper.strip_prefix("NUMPAD") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit() {
            return Some(VIRTUAL_KEY(
                VK_NUMPAD0.0 + u16::from(rest.as_bytes()[0] - b'0'),
            ));
        }
        return match rest {
            "ADD" | "+" => Some(VK_ADD),
            "SUBTRACT" | "-" => Some(VK_SUBTRACT),
            "MULTIPLY" | "*" => Some(VK_MULTIPLY),
            "DIVIDE" | "/" => Some(VK_DIVIDE),
            "DECIMAL" | "." => Some(VK_DECIMAL),
            "ENTER" => Some(VK_RETURN),
            _ => None,
        };
    }

    match upper.as_str() {
        // Modifiers (specific left/right + legacy generic aliases).
        "LCTRL" | "LEFTCTRL" | "CONTROLLEFT" => Some(VK_LCONTROL),
        "RCTRL" | "RIGHTCTRL" | "CONTROLRIGHT" => Some(VK_RCONTROL),
        "CTRL" | "CONTROL" => Some(VK_CONTROL),
        "LSHIFT" | "LEFTSHIFT" | "SHIFTLEFT" => Some(VK_LSHIFT),
        "RSHIFT" | "RIGHTSHIFT" | "SHIFTRIGHT" => Some(VK_RSHIFT),
        "SHIFT" => Some(VK_SHIFT),
        "LALT" | "LEFTALT" | "ALTLEFT" | "LMENU" => Some(VK_LMENU),
        "RALT" | "RIGHTALT" | "ALTRIGHT" | "RMENU" | "ALTGR" => Some(VK_RMENU),
        "ALT" | "OPTION" => Some(VK_MENU),
        "LWIN" | "LEFTWIN" | "WIN" | "META" | "CMD" | "COMMAND" | "SUPER" | "METALEFT"
        | "OSLEFT" => Some(VK_LWIN),
        "RWIN" | "RIGHTWIN" | "METARIGHT" | "OSRIGHT" => Some(VK_RWIN),
        // Whitespace + edit keys.
        "SPACE" | "SPACEBAR" => Some(VK_SPACE),
        "TAB" => Some(VK_TAB),
        "ENTER" | "RETURN" => Some(VK_RETURN),
        "ESC" | "ESCAPE" => Some(VK_ESCAPE),
        "BACKSPACE" | "BACK" => Some(VK_BACK),
        "DEL" | "DELETE" => Some(VK_DELETE),
        "INS" | "INSERT" => Some(VK_INSERT),
        "HOME" => Some(VK_HOME),
        "END" => Some(VK_END),
        "PAGEUP" | "PGUP" | "PRIOR" => Some(VK_PRIOR),
        "PAGEDOWN" | "PGDN" | "NEXT" => Some(VK_NEXT),
        "CONTEXTMENU" | "APPS" | "MENU" => Some(VK_APPS),
        // Lock & system keys.
        "CAPSLOCK" | "CAPS" | "CAPITAL" => Some(VK_CAPITAL),
        "PRINTSCREEN" | "PRTSC" | "SNAPSHOT" => Some(VK_SNAPSHOT),
        "SCROLLLOCK" | "SCROLL" => Some(VK_SCROLL),
        "NUMLOCK" => Some(VK_NUMLOCK),
        "PAUSE" => Some(VK_PAUSE),
        // Arrow keys, including KeyboardEvent.key style ("ArrowUp").
        "UP" | "ARROWUP" => Some(VK_UP),
        "DOWN" | "ARROWDOWN" => Some(VK_DOWN),
        "LEFT" | "ARROWLEFT" => Some(VK_LEFT),
        "RIGHT" | "ARROWRIGHT" => Some(VK_RIGHT),
        // OEM punctuation KeyboardEvent.code names.
        "BRACKETLEFT" => Some(VK_OEM_4),
        "BRACKETRIGHT" => Some(VK_OEM_6),
        "MINUS" => Some(VK_OEM_MINUS),
        "EQUAL" | "PLUS" => Some(VK_OEM_PLUS),
        "COMMA" => Some(VK_OEM_COMMA),
        "PERIOD" => Some(VK_OEM_PERIOD),
        "SLASH" => Some(VK_OEM_2),
        "SEMICOLON" => Some(VK_OEM_1),
        "QUOTE" => Some(VK_OEM_7),
        "BACKSLASH" | "INTLBACKSLASH" => Some(VK_OEM_5),
        "BACKQUOTE" | "GRAVE" => Some(VK_OEM_3),
        // F1..F24.
        s if s.starts_with('F') && s.len() <= 3 => {
            let n: u16 = s[1..].parse().ok()?;
            if (1..=24).contains(&n) {
                // VK_F1 = 0x70, VK_F2 = 0x71, … VK_F24 = 0x87.
                Some(VIRTUAL_KEY(0x6F + n))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_matches_design_recommendation() {
        let p = PenButtonProfile::default();
        assert_eq!(
            p.barrel_1,
            Binding::Shortcut {
                keys: vec![VK_CONTROL],
                mode: TriggerMode::Hold,
            }
        );
        assert_eq!(
            p.barrel_2,
            Binding::Shortcut {
                keys: vec![VK_SHIFT],
                mode: TriggerMode::Hold,
            }
        );
        assert_eq!(
            p.tertiary,
            Binding::Shortcut {
                keys: vec![VK_E],
                mode: TriggerMode::Tap,
            }
        );
        assert_eq!(p.tip_threshold, 0.0);
        assert_eq!(p.tilt_sensitivity, 1.0);
    }

    #[test]
    fn predecessor_compat_uses_e_tap() {
        let p = PenButtonProfile::predecessor_compat();
        assert_eq!(
            p.tertiary,
            Binding::Shortcut {
                keys: vec![VK_E],
                mode: TriggerMode::Tap,
            }
        );
    }

    #[test]
    fn key_from_name_resolves_oem_numpad_and_code_aliases() {
        assert_eq!(key_from_name("["), Some(VK_OEM_4));
        assert_eq!(key_from_name("BracketLeft"), Some(VK_OEM_4));
        assert_eq!(key_from_name("]"), Some(VK_OEM_6));
        assert_eq!(key_from_name("BracketRight"), Some(VK_OEM_6));
        assert_eq!(key_from_name("-"), Some(VK_OEM_MINUS));
        assert_eq!(key_from_name("Minus"), Some(VK_OEM_MINUS));
        assert_eq!(key_from_name("="), Some(VK_OEM_PLUS));
        assert_eq!(key_from_name("Equal"), Some(VK_OEM_PLUS));
        assert_eq!(key_from_name("`"), Some(VK_OEM_3));
        assert_eq!(key_from_name("Backquote"), Some(VK_OEM_3));
        assert_eq!(key_from_name("KeyZ"), Some(VIRTUAL_KEY(b'Z' as u16)));
        assert_eq!(key_from_name("Digit4"), Some(VIRTUAL_KEY(b'4' as u16)));
        assert_eq!(
            key_from_name("Numpad7"),
            Some(VIRTUAL_KEY(VK_NUMPAD0.0 + 7))
        );
        assert_eq!(key_from_name("NumpadAdd"), Some(VK_ADD));
        assert_eq!(key_from_name("CapsLock"), Some(VK_CAPITAL));
        assert_eq!(key_from_name("PrintScreen"), Some(VK_SNAPSHOT));
        assert_eq!(key_from_name("Menu"), Some(VK_APPS));
        assert_eq!(key_from_name("ContextMenu"), Some(VK_APPS));
        assert_eq!(key_from_name("Apps"), Some(VK_APPS));
    }
}
