//! Compact pen-button binding specs for the CLI and scenario files.
//!
//! `SLOT=SPEC` where SLOT is 1, 2 or 3 (barrel 1, barrel 2, tertiary) and
//! SPEC is one of:
//!
//! - `none`
//! - `tap:KEY[+KEY…]`
//! - `hold:KEY[+KEY…]`
//! - `mouse:left|right|middle|x1|x2[:tap|hold]` (default `hold`)
//! - `eraser`
//! - `barrel`
//!
//! KEY: any name the GUI accepts (`ctrl`, `shift`, `alt`, `win`, `space`,
//! `tab`, `esc`, `enter`, arrows, `f1`..`f24`, a letter or a digit; see
//! `penflow_core::inject::binding::key_from_name`). Unspecified slots keep
//! the engine default (hold Ctrl, hold Shift, tap E).

use penflow_core::inject::binding::{
    key_from_name, Binding, MouseButtonKind, PenButtonProfile, TriggerMode,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};

/// Parse one key name (the same names the GUI's bindings use).
pub fn parse_key(name: &str) -> Result<VIRTUAL_KEY, String> {
    key_from_name(name.trim()).ok_or_else(|| format!("unknown key '{name}'"))
}

/// Inverse of [`parse_key`] for display.
pub fn key_name(vk: VIRTUAL_KEY) -> String {
    match vk {
        VK_CONTROL => "Ctrl".into(),
        VK_SHIFT => "Shift".into(),
        VK_MENU => "Alt".into(),
        VK_SPACE => "Space".into(),
        VK_TAB => "Tab".into(),
        VK_ESCAPE => "Esc".into(),
        VK_RETURN => "Enter".into(),
        VIRTUAL_KEY(c) if (c as u8).is_ascii_alphanumeric() && c < 128 => {
            (c as u8 as char).to_string()
        }
        VIRTUAL_KEY(c) => format!("vk{c:#04x}"),
    }
}

/// Parse one binding SPEC.
pub fn parse_binding(spec: &str) -> Result<Binding, String> {
    let spec = spec.trim();
    let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
    let keys = || -> Result<Vec<VIRTUAL_KEY>, String> { arg.split('+').map(parse_key).collect() };
    Ok(match kind.to_ascii_lowercase().as_str() {
        "none" => Binding::None,
        "eraser" => Binding::EraserToggle,
        "barrel" => Binding::Barrel,
        "hold" => Binding::Shortcut {
            keys: keys()?,
            mode: TriggerMode::Hold,
        },
        "tap" => Binding::Shortcut {
            keys: keys()?,
            mode: TriggerMode::Tap,
        },
        "mouse" => {
            let (btn_str, mode_str) = arg.split_once(':').unwrap_or((arg, "hold"));
            let button = match btn_str.trim().to_ascii_lowercase().as_str() {
                "left" => MouseButtonKind::Left,
                "right" => MouseButtonKind::Right,
                "middle" => MouseButtonKind::Middle,
                "x1" | "back" => MouseButtonKind::X1,
                "x2" | "forward" => MouseButtonKind::X2,
                other => return Err(format!("unknown mouse button '{other}'")),
            };
            let mode = match mode_str.trim().to_ascii_lowercase().as_str() {
                "hold" => TriggerMode::Hold,
                "tap" => TriggerMode::Tap,
                other => return Err(format!("unknown mouse trigger mode '{other}'")),
            };
            Binding::Mouse { button, mode }
        }
        other => return Err(format!("unknown binding kind '{other}'")),
    })
}

/// Apply `SLOT=SPEC` assignments on top of the default profile.
pub fn parse_profile<'a>(
    assignments: impl IntoIterator<Item = &'a str>,
) -> Result<PenButtonProfile, String> {
    let mut p = PenButtonProfile::default();
    for a in assignments {
        let (slot, spec) = a
            .split_once('=')
            .ok_or_else(|| format!("expected SLOT=SPEC, got '{a}'"))?;
        let b = parse_binding(spec)?;
        match slot.trim() {
            "1" => p.barrel_1 = b,
            "2" => p.barrel_2 = b,
            "3" => p.tertiary = b,
            other => return Err(format!("slot must be 1, 2 or 3, got '{other}'")),
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_kind() {
        let p = parse_profile(["1=mouse:middle", "2=hold:ctrl+shift", "3=tap:ctrl+z"]).unwrap();
        assert_eq!(
            p.barrel_1,
            Binding::Mouse {
                button: MouseButtonKind::Middle,
                mode: TriggerMode::Hold,
            }
        );
        assert_eq!(
            p.barrel_2,
            Binding::Shortcut {
                keys: vec![VK_CONTROL, VK_SHIFT],
                mode: TriggerMode::Hold,
            }
        );
        assert_eq!(
            p.tertiary,
            Binding::Shortcut {
                keys: vec![VK_CONTROL, VIRTUAL_KEY(0x5A)],
                mode: TriggerMode::Tap,
            }
        );
        assert_eq!(
            parse_binding("tap:e").unwrap(),
            Binding::Shortcut {
                keys: vec![VIRTUAL_KEY(0x45)],
                mode: TriggerMode::Tap,
            }
        );
        assert_eq!(
            parse_binding("mouse:x1:tap").unwrap(),
            Binding::Mouse {
                button: MouseButtonKind::X1,
                mode: TriggerMode::Tap,
            }
        );
        assert!(parse_binding("mouse:x").is_err());
        assert_eq!(key_name(parse_key("space").unwrap()), "Space");
    }
}
