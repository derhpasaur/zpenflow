//! Persistent user settings for the Penflow GUI.
//!
//! Stored at `%APPDATA%/Penflow/settings.json`. Read once at app startup,
//! mutated via the `save_settings` / `set_topology` Tauri commands and
//! external Win+P topology sync, and re-read by the `Service` whenever it
//! accepts a new connection.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

/// Top-level user-facing configuration. Defaults match the values that
/// the predecessor `run_session` example used as hardcoded constants.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    /// Virtual display resolution to publish through the bundled VDD.
    /// The engine captures whatever mode Windows enumerates after the
    /// VDD is enabled, so changing this affects the next tablet session.
    #[serde(default)]
    pub vdd_resolution: DisplayResolution,
    /// Encoder bitrate in bits per second.
    #[serde(default = "default_bitrate")]
    pub bitrate_bps: u32,
    /// Capture / encode frame rate. 120 matches the MovinkPad's panel.
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Codec to ask NVENC for.
    #[serde(default = "default_codec")]
    pub codec: SettingsCodec,
    /// Pen-button bindings (slot 0 = barrel button 1, slot 1 = barrel
    /// button 2, slot 2 = tertiary). Mirrors `Binding` in design.md §6.6.
    #[serde(default)]
    pub bindings: PenBindings,
    /// User-created named macros referenced by `Binding::Macro`.
    #[serde(default)]
    pub macros: Vec<MacroDefinition>,
    /// Pen pressure response curve and input/output deadzones. Applied live
    /// to active sessions as well as persisted across restarts.
    #[serde(default)]
    pub pressure_curve: PressureCurveSettings,
    /// Pen tilt sensitivity multiplier (`0.0..=2.0`, default `1.0`). Applied
    /// live to active sessions alongside pen-button bindings.
    #[serde(default = "default_tilt_sensitivity")]
    pub tilt_sensitivity: f32,
    /// Run on Windows logon. Implemented by writing the executable path
    /// to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
    #[serde(default)]
    pub autostart: bool,
    /// Re-launch elevated when the GUI starts unelevated. The pen
    /// `InputInjector` works without admin on the dev rig, but some
    /// applications (e.g. UAC-elevated Krita) only accept input from
    /// elevated injectors.
    #[serde(default)]
    pub run_as_admin: bool,
    /// Show the latency HUD overlay on the Android client. Default on.
    /// Toggling this requires the Android client to reconnect — the
    /// flag is sent during the session's `MSG_CLIENT_CONFIG` handshake.
    #[serde(default = "default_hud_enabled")]
    pub hud_enabled: bool,
    /// Active display topology: `Extend` (virtual desktop), `Duplicate`
    /// (mirrored physical display), or `PenOnly` (blank input surface).
    #[serde(default)]
    pub topology: TopologyMode,
    /// Maximum aspect-fit GPU downscale resolution used in Duplicate mode.
    /// Defaults to following `vdd_resolution` (Match Extend).
    #[serde(default)]
    pub duplicate_resolution: DuplicateResolution,
    /// Optional physical monitor GDI device name (e.g. `\\.\DISPLAY1`) for
    /// `Duplicate` and `PenOnly` modes. `None` defaults to the primary monitor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_monitor: Option<String>,
    /// Optional exact DXGI adapter description (`DXGI_ADAPTER_DESC1::Description`)
    /// to pin the Virtual Display Driver (`MttVDD`) onto in Extend mode.
    /// `None` writes `default` to `vdd_settings.xml` (system default).
    #[serde(
        default,
        deserialize_with = "deserialize_vdd_gpu",
        skip_serializing_if = "Option::is_none"
    )]
    pub vdd_gpu: Option<String>,
    /// Drop incoming touch/hand-gesture events server-side.
    /// Lets users palm-rest on the tablet without the OS
    /// interpreting fingers as taps. Pen samples are unaffected.
    #[serde(default)]
    pub disable_touch: bool,
    /// Language of the window and the tray menu. `System` follows the
    /// Windows display language (Chinese if it is Chinese, else English).
    #[serde(default)]
    pub language: Language,
    /// Color theme of the GUI window, backdrop, and titlebar.
    /// `System` follows Windows' light/dark app mode.
    #[serde(default)]
    pub theme: ThemePreference,
}

fn default_hud_enabled() -> bool {
    true
}

fn default_tilt_sensitivity() -> f32 {
    1.0
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            vdd_resolution: DisplayResolution::default(),
            bitrate_bps: default_bitrate(),
            fps: default_fps(),
            codec: default_codec(),
            bindings: PenBindings::default(),
            macros: Vec::new(),
            pressure_curve: PressureCurveSettings::default(),
            tilt_sensitivity: default_tilt_sensitivity(),
            autostart: false,
            run_as_admin: false,
            hud_enabled: default_hud_enabled(),
            topology: TopologyMode::default(),
            duplicate_resolution: DuplicateResolution::default(),
            target_monitor: None,
            disable_touch: false,
            vdd_gpu: None,
            language: Language::default(),
            theme: ThemePreference::default(),
        }
    }
}

/// UI language. See `Settings::language`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    En,
    Zh,
}

impl Language {
    /// Whether the UI shows Chinese: chosen, or `System` on a Windows
    /// whose display language is Chinese.
    pub fn is_chinese(self) -> bool {
        match self {
            Language::Zh => true,
            Language::En => false,
            Language::System => system_language_is_chinese(),
        }
    }
}

#[cfg(windows)]
pub fn system_language_is_chinese() -> bool {
    // LANG_CHINESE = 0x04 in the primary-language bits of the LANGID.
    let langid = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    langid & 0x3ff == 0x04
}

#[cfg(not(windows))]
pub fn system_language_is_chinese() -> bool {
    false
}

/// UI color theme preference. See `Settings::theme`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

/// Display topology preference (`extend` / `duplicate` / `pen_only`). See `Settings::topology`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TopologyMode {
    #[default]
    Extend,
    Duplicate,
    PenOnly,
}

fn default_bitrate() -> u32 {
    25_000_000
}

pub const DEFAULT_FPS: u32 = 120;
pub const MIN_FPS: u32 = 24;
pub const MAX_FPS: u32 = 165;

fn default_fps() -> u32 {
    DEFAULT_FPS
}
fn default_codec() -> SettingsCodec {
    SettingsCodec::Hevc
}

pub const DEFAULT_VDD_WIDTH: u32 = 2880;
pub const DEFAULT_VDD_HEIGHT: u32 = 1800;
pub const MIN_VDD_WIDTH: u32 = 640;
pub const MIN_VDD_HEIGHT: u32 = 480;
pub const MAX_VDD_WIDTH: u32 = 7680;
pub const MAX_VDD_HEIGHT: u32 = 4320;

/// Width/height for the on-demand virtual display. Keep dimensions even:
/// D3D11 texture conversion and hardware encoders expect 4:2:0-friendly
/// frame sizes.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DisplayResolution {
    #[serde(default = "default_vdd_width")]
    pub width: u32,
    #[serde(default = "default_vdd_height")]
    pub height: u32,
}

impl Default for DisplayResolution {
    fn default() -> Self {
        Self {
            width: DEFAULT_VDD_WIDTH,
            height: DEFAULT_VDD_HEIGHT,
        }
    }
}

fn default_vdd_width() -> u32 {
    DEFAULT_VDD_WIDTH
}

fn default_vdd_height() -> u32 {
    DEFAULT_VDD_HEIGHT
}

impl DisplayResolution {
    pub fn validate(self) -> Result<(), String> {
        if !(MIN_VDD_WIDTH..=MAX_VDD_WIDTH).contains(&self.width) {
            return Err(format!(
                "resolution width must be between {MIN_VDD_WIDTH} and {MAX_VDD_WIDTH}"
            ));
        }
        if !(MIN_VDD_HEIGHT..=MAX_VDD_HEIGHT).contains(&self.height) {
            return Err(format!(
                "resolution height must be between {MIN_VDD_HEIGHT} and {MAX_VDD_HEIGHT}"
            ));
        }
        if self.width % 2 != 0 || self.height % 2 != 0 {
            return Err("resolution width and height must be even numbers".into());
        }
        Ok(())
    }
}

/// Duplicate-mode GPU downscale target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DuplicateResolution {
    /// Follow `Settings::vdd_resolution` (default).
    #[default]
    MatchExtend,
    /// Match the connected Android device's native display resolution.
    Native,
    /// Explicit aspect-fit cap (preset or custom dimensions).
    Fixed { width: u32, height: u32 },
}

impl DuplicateResolution {
    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::MatchExtend | Self::Native => Ok(()),
            Self::Fixed { width, height } => DisplayResolution { width, height }.validate(),
        }
    }
}

impl<'de> Deserialize<'de> for DuplicateResolution {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "mode", rename_all = "snake_case")]
        enum Tagged {
            MatchExtend,
            Native,
            Fixed { width: u32, height: u32 },
        }

        // Strict legacy `{ "width": ..., "height": ... }` (no defaults, no extra fields)
        // so unknown `{ "mode": "..." }` values are still rejected cleanly by parse_lenient.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyFixed {
            width: u32,
            height: u32,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Tagged(Tagged),
            Legacy(LegacyFixed),
        }

        match Wire::deserialize(deserializer)? {
            Wire::Tagged(Tagged::MatchExtend) => Ok(Self::MatchExtend),
            Wire::Tagged(Tagged::Native) => Ok(Self::Native),
            Wire::Tagged(Tagged::Fixed { width, height }) => Ok(Self::Fixed { width, height }),
            Wire::Legacy(LegacyFixed { width, height }) => Ok(Self::Fixed { width, height }),
        }
    }
}

/// Normalize empty/whitespace strings and case-insensitive `"default"` to `None`,
/// preserving non-default adapter descriptions verbatim for exact DXGI matching.
pub fn normalize_vdd_gpu(raw: Option<String>) -> Option<String> {
    let s = raw?;
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        None
    } else {
        Some(s)
    }
}

fn deserialize_vdd_gpu<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(normalize_vdd_gpu(raw))
}

#[cfg(windows)]
pub fn resolve_vdd_gpu_against(
    preferred: Option<&str>,
    adapters: &[penflow_core::GpuAdapterInfo],
) -> Option<String> {
    let want = preferred?;
    let trimmed = want.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return None;
    }
    if let Some(exact) = adapters.iter().find(|a| a.name == want) {
        return Some(exact.name.clone());
    }
    if let Some(ci) = adapters
        .iter()
        .find(|a| a.name.trim().eq_ignore_ascii_case(trimmed))
    {
        return Some(ci.name.clone());
    }
    eprintln!(
        "[vdd] saved GPU '{want}' is not present among current adapters; falling back to default"
    );
    None
}

/// Resolve `Settings::vdd_gpu` against currently enumerated DXGI adapters.
/// Returns the matched adapter's exact DXGI name, or `None` (write `default`)
/// if unset or currently absent.
#[cfg(windows)]
pub fn resolve_installed_vdd_gpu(preferred: Option<&str>) -> Option<String> {
    let want = preferred?;
    let trimmed = want.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return None;
    }
    match penflow_core::Engine::list_gpu_adapters() {
        Ok(adapters) => resolve_vdd_gpu_against(Some(want), &adapters),
        Err(e) => {
            eprintln!("[vdd] failed to enumerate GPU adapters ({e}); falling back to default");
            None
        }
    }
}

#[cfg(not(windows))]
pub fn resolve_installed_vdd_gpu(_preferred: Option<&str>) -> Option<String> {
    None
}

/// Serializable shadow of `penflow_core::inject::pressure::PressureCurve`.
/// Keeps `serde` out of `penflow-core` while round-tripping cleanly in
/// `settings.json` and Tauri IPC commands.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct PressureCurveSettings {
    #[serde(default = "default_curve_x1")]
    pub x1: f32,
    #[serde(default = "default_curve_y1")]
    pub y1: f32,
    #[serde(default = "default_curve_x2")]
    pub x2: f32,
    #[serde(default = "default_curve_y2")]
    pub y2: f32,
    #[serde(default)]
    pub input_min: f32,
    #[serde(default = "default_curve_max")]
    pub input_max: f32,
    #[serde(default)]
    pub output_min: f32,
    #[serde(default = "default_curve_max")]
    pub output_max: f32,
}

fn default_curve_x1() -> f32 {
    0.25
}
fn default_curve_y1() -> f32 {
    0.25
}
fn default_curve_x2() -> f32 {
    0.75
}
fn default_curve_y2() -> f32 {
    0.75
}
fn default_curve_max() -> f32 {
    1.0
}

impl Default for PressureCurveSettings {
    fn default() -> Self {
        Self {
            x1: default_curve_x1(),
            y1: default_curve_y1(),
            x2: default_curve_x2(),
            y2: default_curve_y2(),
            input_min: 0.0,
            input_max: default_curve_max(),
            output_min: 0.0,
            output_max: default_curve_max(),
        }
    }
}

impl PressureCurveSettings {
    pub fn validate(self) -> Result<(), String> {
        let fields = [
            ("x1", self.x1),
            ("y1", self.y1),
            ("x2", self.x2),
            ("y2", self.y2),
            ("input_min", self.input_min),
            ("input_max", self.input_max),
            ("output_min", self.output_min),
            ("output_max", self.output_max),
        ];
        for (name, v) in fields {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(format!("pressure_curve.{name} must be between 0.0 and 1.0"));
            }
        }
        if self.input_max - self.input_min < 0.009 {
            return Err("pressure_curve.input_max must be at least 0.01 above input_min".into());
        }
        if self.output_min > self.output_max {
            return Err("pressure_curve.output_min must not exceed output_max".into());
        }
        Ok(())
    }

    pub fn to_core(self) -> penflow_core::inject::pressure::PressureCurve {
        penflow_core::inject::pressure::PressureCurve::new(
            self.x1,
            self.y1,
            self.x2,
            self.y2,
            self.input_min,
            self.input_max,
            self.output_min,
            self.output_max,
        )
    }
}

impl From<PressureCurveSettings> for penflow_core::inject::pressure::PressureCurve {
    fn from(c: PressureCurveSettings) -> Self {
        c.to_core()
    }
}

pub fn validate(s: &Settings) -> Result<(), String> {
    s.vdd_resolution.validate()?;
    s.duplicate_resolution.validate()?;
    if !(MIN_FPS..=MAX_FPS).contains(&s.fps) {
        return Err(format!("fps must be between {MIN_FPS} and {MAX_FPS}"));
    }
    if let Some(ref dev) = s.target_monitor {
        if dev.trim().is_empty() {
            return Err("target_monitor must not be empty".into());
        }
    }
    if let Some(ref gpu) = s.vdd_gpu {
        if gpu.trim().is_empty() {
            return Err("vdd_gpu must not be empty".into());
        }
        if gpu.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
            return Err("vdd_gpu must not contain control characters".into());
        }
    }
    s.pressure_curve.validate()?;
    if !s.tilt_sensitivity.is_finite() || !(0.0..=2.0).contains(&s.tilt_sensitivity) {
        return Err("tilt_sensitivity must be between 0.0 and 2.0".into());
    }
    let mut seen_ids = std::collections::HashSet::with_capacity(s.macros.len());
    for m in &s.macros {
        let id = m.id.trim();
        if id.is_empty() {
            return Err("macro id must not be empty".into());
        }
        if !seen_ids.insert(id) {
            return Err(format!("duplicate macro id '{id}'"));
        }
        validate_macro_steps(&format!("macros.{id}"), &m.steps)?;
    }
    s.bindings.validate()
}

/// Local serializable shadow of `penflow_core::encoder::Codec`. Wrapper
/// avoids forcing a serde dependency on the engine crate.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingsCodec {
    H264,
    Hevc,
}

impl From<SettingsCodec> for penflow_core::encoder::Codec {
    fn from(c: SettingsCodec) -> Self {
        match c {
            SettingsCodec::H264 => penflow_core::encoder::Codec::H264,
            SettingsCodec::Hevc => penflow_core::encoder::Codec::Hevc,
        }
    }
}

/// Per-button bindings for the pen's barrel + tertiary switches.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PenBindings {
    pub button_0: Binding,
    pub button_1: Binding,
    pub button_2: Binding,
}

impl PenBindings {
    pub fn validate(&self) -> Result<(), String> {
        for (slot, b) in [
            ("button_0", &self.button_0),
            ("button_1", &self.button_1),
            ("button_2", &self.button_2),
        ] {
            b.validate(slot)?;
        }
        Ok(())
    }
}

impl Default for PenBindings {
    fn default() -> Self {
        // Overrule the engine's `PenButtonProfile::default()`
        // to match with Windows Ink pen implementation.
        // Hold-to-erase on barrel-1, barrel switch on barrel-2,
        // right-click tap on tertiary.
        Self {
            button_0: Binding::Eraser,
            button_1: Binding::Barrel,
            button_2: Binding::Mouse {
                button: MouseButton::Right,
                mode: TriggerMode::Tap,
            },
        }
    }
}

/// How a key shortcut or mouse button binding behaves across press/release.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TriggerMode {
    #[default]
    Tap,
    Hold,
}

/// A named, reusable macro sequence managed on the Macros pane and
/// referenced by ID from `Binding::Macro`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MacroDefinition {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub steps: Vec<MacroStepSetting>,
}

fn validate_macro_steps(label: &str, steps: &[MacroStepSetting]) -> Result<(), String> {
    let max_steps = penflow_core::inject::binding::MAX_MACRO_STEPS;
    let max_delay = penflow_core::inject::binding::MAX_MACRO_DELAY_MS;
    if steps.len() > max_steps {
        return Err(format!("{label} exceeds {max_steps} steps"));
    }
    for step in steps {
        if let MacroStepSetting::DelayMs { ms } = step {
            if *ms > max_delay {
                return Err(format!("{label} delay {ms} ms exceeds {max_delay} ms"));
            }
        }
    }
    Ok(())
}

/// One atomic step inside a persisted `Binding::Macro`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MacroStepSetting {
    KeyTap {
        #[serde(default)]
        keys: Vec<String>,
    },
    KeyDown {
        #[serde(default)]
        keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    KeyUp {
        #[serde(default)]
        keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    MouseTap {
        button: MouseButton,
    },
    MouseDown {
        button: MouseButton,
    },
    MouseUp {
        button: MouseButton,
    },
    DelayMs {
        ms: u32,
    },
}

/// One pen-button → input-action mapping. Mirrors the OTD-inspired
/// `Binding` enum in `penflow-core::inject::binding`. Deserialization accepts
/// both the current schema (`shortcut`, `mouse`, `macro`) and legacy
/// `settings.json` entries (`key_tap`, `key_hold`, `key_chord`, `mouse_button`).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Binding {
    /// Do nothing on press / release.
    None,
    /// Single key or multi-key shortcut dispatched in `Tap` or `Hold` mode.
    Shortcut {
        keys: Vec<String>,
        #[serde(default)]
        mode: TriggerMode,
    },
    /// Synthesize a mouse button in `Tap` or `Hold` mode.
    Mouse {
        button: MouseButton,
        #[serde(default)]
        mode: TriggerMode,
    },
    /// Finite action sequence executed to completion on button press.
    /// References a saved macro in `Settings::macros` by `macro_id`, or
    /// carries inline `steps` for backward compatibility.
    Macro {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        macro_id: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        steps: Vec<MacroStepSetting>,
    },
    /// Hold the pen's eraser state for the lifetime of the press.
    Eraser,
    /// Assert the native Windows Ink barrel switch while pressed.
    Barrel,
}

impl Binding {
    fn validate(&self, slot: &str) -> Result<(), String> {
        if let Binding::Macro { steps, .. } = self {
            validate_macro_steps(&format!("bindings.{slot} macro"), steps)?;
        }
        Ok(())
    }
}

fn split_legacy_spec(spec: &str) -> Vec<String> {
    spec.split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RawBinding {
    None,
    Shortcut {
        #[serde(default)]
        keys: Vec<String>,
        #[serde(default)]
        mode: TriggerMode,
    },
    Mouse {
        button: MouseButton,
        #[serde(default)]
        mode: TriggerMode,
    },
    Macro {
        #[serde(default)]
        macro_id: Option<String>,
        #[serde(default)]
        steps: Vec<MacroStepSetting>,
    },
    Eraser,
    Barrel,
    // Legacy variants from pre-0.3.2 settings.json files:
    KeyTap {
        key: String,
    },
    KeyHold {
        key: String,
    },
    KeyChord {
        keys: Vec<String>,
    },
    MouseButton {
        button: MouseButton,
    },
}

impl<'de> Deserialize<'de> for Binding {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = RawBinding::deserialize(deserializer)?;
        Ok(match raw {
            RawBinding::None => Binding::None,
            RawBinding::Shortcut { keys, mode } => Binding::Shortcut { keys, mode },
            RawBinding::Mouse { button, mode } => Binding::Mouse { button, mode },
            RawBinding::Macro { macro_id, steps } => Binding::Macro { macro_id, steps },
            RawBinding::Eraser => Binding::Eraser,
            RawBinding::Barrel => Binding::Barrel,
            RawBinding::KeyTap { key } => Binding::Shortcut {
                keys: split_legacy_spec(&key),
                mode: TriggerMode::Tap,
            },
            RawBinding::KeyHold { key } => Binding::Shortcut {
                keys: split_legacy_spec(&key),
                mode: TriggerMode::Hold,
            },
            RawBinding::KeyChord { keys } => Binding::Shortcut {
                keys,
                mode: TriggerMode::Hold,
            },
            RawBinding::MouseButton { button } => Binding::Mouse {
                button,
                mode: TriggerMode::Hold,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Returns the path to `settings.json` under `%APPDATA%/Penflow/`. The
/// directory is created on demand when saving.
pub fn settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Penflow").join("settings.json")
}

/// Load settings from disk. A missing file gives defaults. A file that
/// doesn't fully parse (hand edit, or a setting written by a newer version
/// after a downgrade) keeps every field that still parses; only the
/// others fall back to defaults. The original file is copied aside first,
/// because the next save overwrites it. Never fatal: a bad settings file
/// must not keep the GUI from starting.
pub fn load() -> Settings {
    let path = settings_path();
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("[settings] no file at {}; using defaults", path.display());
            return Settings::default();
        }
        Err(e) => {
            eprintln!(
                "[settings] read {} failed: {e}; using defaults",
                path.display()
            );
            return Settings::default();
        }
    };
    let parsed = parse_lenient(&bytes);
    if parsed.clean {
        return parsed.settings;
    }
    let backup = path.with_extension(format!(
        "{}.bad.json",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    ));
    match std::fs::copy(&path, &backup) {
        Ok(_) => eprintln!("[settings] kept the original as {}", backup.display()),
        Err(e) => eprintln!("[settings] could not back up {}: {e}", path.display()),
    }
    if parsed.reset.is_empty() {
        eprintln!(
            "[settings] {} is not valid JSON; using defaults",
            path.display()
        );
    } else {
        eprintln!(
            "[settings] {}: reset to defaults: {}",
            path.display(),
            parsed.reset.join(", ")
        );
    }
    parsed.settings
}

/// Result of [`parse_lenient`].
#[derive(Debug)]
pub struct Parsed {
    pub settings: Settings,
    /// True if the file parsed as is.
    pub clean: bool,
    /// Top-level fields whose stored value was rejected (empty when the
    /// file wasn't a JSON object at all).
    pub reset: Vec<String>,
}

/// Parse settings, keeping every top-level field that deserializes and
/// falling back to the default for the ones that don't.
pub fn parse_lenient(bytes: &[u8]) -> Parsed {
    let Ok(serde_json::Value::Object(mut stored)) =
        serde_json::from_slice::<serde_json::Value>(bytes)
    else {
        return Parsed {
            settings: Settings::default(),
            clean: false,
            reset: Vec::new(),
        };
    };
    // Migrate legacy `"screen_off": true` -> `"topology": "pen_only"` before
    // serde drops unknown fields.
    let legacy_screen_off = stored.remove("screen_off").and_then(|v| v.as_bool());
    if legacy_screen_off == Some(true)
        && stored.get("topology").and_then(|v| v.as_str()) == Some("duplicate")
    {
        stored.insert(
            "topology".into(),
            serde_json::Value::String("pen_only".into()),
        );
    }
    if let Ok(settings) =
        serde_json::from_value::<Settings>(serde_json::Value::Object(stored.clone()))
    {
        return Parsed {
            settings,
            clean: true,
            reset: Vec::new(),
        };
    }
    let mut merged = match serde_json::to_value(Settings::default()) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    let mut reset = Vec::new();
    for (key, value) in stored {
        let mut candidate = merged.clone();
        candidate.insert(key.clone(), value);
        if serde_json::from_value::<Settings>(serde_json::Value::Object(candidate.clone())).is_ok()
        {
            merged = candidate;
        } else {
            reset.push(key);
        }
    }
    let settings = serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_default();
    Parsed {
        settings,
        clean: false,
        reset,
    }
}

/// Process-wide lock serializing writes to `settings.json` and its
/// `.json.tmp` sibling so `save_settings`, `set_topology`, and `service.rs`'s
/// Win+P background writer never collide on the tempfile or overwrite a newer
/// snapshot with a stale one.
///
/// Lock hierarchy: `AppState::save_lock` (tokio) -> `SAVE_FILE_LOCK` (std) ->
/// `SharedSettings` (`RwLock`). Never hold `SharedSettings` across disk I/O.
static SAVE_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn write_atomic_locked(path: &std::path::Path, s: &Settings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        let json = serde_json::to_vec_pretty(s)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        f.write_all(&json)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Snapshot `shared` under `SAVE_FILE_LOCK`, persist it atomically, and
/// return the exact snapshot written to disk. Acquiring `SAVE_FILE_LOCK`
/// before cloning prevents a queued Win+P background writer from flushing a
/// snapshot older than a concurrent `save_settings` or `set_topology` commit.
pub fn save_shared(shared: &SharedSettings) -> std::io::Result<Settings> {
    save_shared_to_path(&settings_path(), shared)
}

fn save_shared_to_path(
    path: &std::path::Path,
    shared: &SharedSettings,
) -> std::io::Result<Settings> {
    let _guard = SAVE_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let snapshot = shared.read().expect("settings poisoned").clone();
    write_atomic_locked(path, &snapshot)?;
    Ok(snapshot)
}

/// Compute a new `Settings` snapshot from `shared`, persist it atomically,
/// and commit it to `shared` — all serialized under `SAVE_FILE_LOCK`.
///
/// `SharedSettings` is dropped before disk I/O so `event_pump` (Win+P sync)
/// never blocks on filesystem writes; if a Win+P update lands mid-write,
/// `commit` preserves the newer `topology` and the queued `save_shared`
/// immediately flushes the merged result.
pub fn save_and_commit<T>(
    shared: &SharedSettings,
    prepare: impl FnOnce(&Settings) -> Settings,
    commit: impl FnOnce(&mut Settings, Settings) -> T,
) -> std::io::Result<T> {
    save_and_commit_to_path(&settings_path(), shared, prepare, commit)
}

fn save_and_commit_to_path<T>(
    path: &std::path::Path,
    shared: &SharedSettings,
    prepare: impl FnOnce(&Settings) -> Settings,
    commit: impl FnOnce(&mut Settings, Settings) -> T,
) -> std::io::Result<T> {
    let _guard = SAVE_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let to_disk = {
        let cur = shared.read().expect("settings poisoned");
        prepare(&cur)
    };
    write_atomic_locked(path, &to_disk)?;
    let mut cur = shared.write().expect("settings poisoned");
    Ok(commit(&mut cur, to_disk))
}

pub fn installed_vdd_settings_path() -> PathBuf {
    PathBuf::from(r"C:\VirtualDisplayDriver\vdd_settings.xml")
}

pub fn write_installed_vdd_settings(s: &Settings, gpu_name: Option<&str>) -> std::io::Result<()> {
    write_vdd_settings_file(&installed_vdd_settings_path(), s, gpu_name, true)
}

pub fn write_vdd_settings_file(
    path: &std::path::Path,
    s: &Settings,
    gpu_name: Option<&str>,
    create_parent: bool,
) -> std::io::Result<()> {
    validate(s).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    if create_parent {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let xml = render_vdd_settings_xml(s.vdd_resolution, s.fps, gpu_name);
    refuse_reparse_points(path)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: never write through a link.
        opts.custom_flags(0x0020_0000);
    }
    let mut f = opts.open(path)?;
    std::io::Write::write_all(&mut f, xml.as_bytes())
}

fn xml_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// `C:\VirtualDisplayDriver` is created by the VDD driver under the
/// drive root, so it inherits "Authenticated Users: Modify": any local
/// user can replace it with a junction or the file with a link. Penflow
/// often writes here elevated; following such a link would let a normal
/// user aim an administrator write at any folder. Refuse instead.
fn refuse_reparse_points(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        for p in [Some(path), path.parent()].into_iter().flatten() {
            match std::fs::symlink_metadata(p) {
                Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "{} is a link or junction; not writing through it",
                            p.display()
                        ),
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

fn render_vdd_settings_xml(
    resolution: DisplayResolution,
    fps: u32,
    gpu_name: Option<&str>,
) -> String {
    let preferred_hz = if fps > 0 { fps } else { DEFAULT_FPS };
    let mut rates = vec![60u32, 90, 120];
    if !rates.contains(&preferred_hz) {
        rates.push(preferred_hz);
        rates.sort_unstable();
    }
    let global_rates: String = rates
        .iter()
        .map(|r| format!("        <g_refresh_rate>{r}</g_refresh_rate>"))
        .collect::<Vec<_>>()
        .join("\n");

    let friendly_gpu = gpu_name
        .filter(|g| {
            let trimmed = g.trim();
            !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("default")
        })
        .map(xml_escape_text)
        .unwrap_or_else(|| "default".to_string());

    format!(
        r#"<?xml version='1.0' encoding='utf-8'?>
<vdd_settings>
    <monitors>
        <count>1</count>
    </monitors>
    <gpu>
        <friendlyname>{friendly_gpu}</friendlyname>
    </gpu>
    <global>
{global_rates}
    </global>
    <resolutions>
        <resolution>
            <width>{}</width>
            <height>{}</height>
            <refresh_rate>{preferred_hz}</refresh_rate>
        </resolution>
    </resolutions>
    <options>
        <CustomEdid>false</CustomEdid>
        <PreventSpoof>false</PreventSpoof>
        <EdidCeaOverride>false</EdidCeaOverride>
        <!-- HardwareCursor=true: the OS does NOT paint the cursor into the
             VDD framebuffer (no DWM software-cursor compose step on this
             monitor). The capture pipeline composites the cursor itself
             via penflow-core::cursor_blit just before NV12 conversion,
             using the position+shape DDA reports through
             DXGI_OUTDUPL_FRAME_INFO. Saves the one-frame DWM-compose
             latency the false setting paid for; cost is ~10-30 µs/frame
             of GPU blit. -->
        <HardwareCursor>true</HardwareCursor>
        <SDR10bit>false</SDR10bit>
        <HDRPlus>false</HDRPlus>
        <logging>false</logging>
        <debuglogging>false</debuglogging>
    </options>
</vdd_settings>
"#,
        resolution.width, resolution.height
    )
}

/// Process-wide settings cell. The Tauri app holds this in its managed
/// state so commands can read+write under a single lock; the running
/// `Service` clones a fresh snapshot at the start of each session.
pub type SharedSettings = Arc<RwLock<Settings>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_vdd_resolution_is_valid() {
        validate(&Settings::default()).expect("default settings should be valid");
    }

    /// A normal user can swap `C:\VirtualDisplayDriver` for a junction
    /// (the folder is user-modifiable). An elevated write must not follow
    /// it into the junction's target.
    #[cfg(windows)]
    #[test]
    fn vdd_settings_write_does_not_follow_a_junction() {
        let root = std::env::temp_dir().join(format!("penflow-junction-{}", std::process::id()));
        let target = root.join("protected");
        let link = root.join("VirtualDisplayDriver");
        std::fs::create_dir_all(&target).unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "mklink /J failed");

        let r = write_vdd_settings_file(
            &link.join("vdd_settings.xml"),
            &Settings::default(),
            None,
            true,
        );
        let leaked = target.join("vdd_settings.xml").exists();
        let _ = std::fs::remove_dir(&link);
        let _ = std::fs::remove_dir_all(&root);
        assert!(r.is_err(), "wrote through the junction");
        assert!(!leaked, "file appeared in the junction's target");

        // A plain folder still works.
        let plain = std::env::temp_dir().join(format!("penflow-plain-{}", std::process::id()));
        write_vdd_settings_file(
            &plain.join("vdd_settings.xml"),
            &Settings::default(),
            None,
            true,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&plain);
    }

    #[test]
    fn vdd_xml_uses_selected_resolution() {
        let xml = render_vdd_settings_xml(
            DisplayResolution {
                width: 1920,
                height: 1200,
            },
            120,
            None,
        );
        assert!(xml.contains("<width>1920</width>"));
        assert!(xml.contains("<height>1200</height>"));
        assert!(xml.contains("<refresh_rate>120</refresh_rate>"));
    }

    #[test]
    fn vdd_resolution_rejects_odd_dimensions() {
        let err = DisplayResolution {
            width: 1921,
            height: 1200,
        }
        .validate()
        .expect_err("odd width should be rejected");
        assert!(err.contains("even"));
    }

    #[test]
    fn vdd_xml_publishes_selected_and_custom_refresh_rates() {
        let xml = render_vdd_settings_xml(
            DisplayResolution {
                width: 2880,
                height: 1800,
            },
            75,
            None,
        );
        assert!(xml.contains("<g_refresh_rate>75</g_refresh_rate>"));
        assert!(xml.contains("<refresh_rate>75</refresh_rate>"));

        let xml_preset = render_vdd_settings_xml(
            DisplayResolution {
                width: 2880,
                height: 1800,
            },
            90,
            None,
        );
        assert!(xml_preset.contains("<refresh_rate>90</refresh_rate>"));
        assert_eq!(
            xml_preset
                .matches("<g_refresh_rate>90</g_refresh_rate>")
                .count(),
            1
        );
    }

    #[test]
    fn vdd_gpu_normalizes_empty_and_default_and_round_trips() {
        for raw in [
            br#"{"fps": 120}"#.as_slice(),
            br#"{"vdd_gpu": null}"#,
            br#"{"vdd_gpu": ""}"#,
            br#"{"vdd_gpu": "   "}"#,
            br#"{"vdd_gpu": "default"}"#,
            br#"{"vdd_gpu": "DEFAULT"}"#,
        ] {
            let p = parse_lenient(raw);
            assert!(
                p.clean,
                "expected clean parse for {}",
                String::from_utf8_lossy(raw)
            );
            assert_eq!(p.settings.vdd_gpu, None);
        }

        let s = Settings {
            vdd_gpu: Some("Intel(R) UHD Graphics".into()),
            ..Default::default()
        };
        validate(&s).expect("valid vdd_gpu");
        let bytes = serde_json::to_vec(&s).unwrap();
        let parsed = parse_lenient(&bytes);
        assert!(parsed.clean);
        assert_eq!(
            parsed.settings.vdd_gpu.as_deref(),
            Some("Intel(R) UHD Graphics")
        );

        // Invalid JSON type resets only vdd_gpu leniently.
        let bad = parse_lenient(br#"{"fps": 90, "vdd_gpu": 42}"#);
        assert!(!bad.clean);
        assert_eq!(bad.reset, vec!["vdd_gpu".to_string()]);
        assert_eq!(bad.settings.fps, 90);
        assert_eq!(bad.settings.vdd_gpu, None);
    }

    #[test]
    fn vdd_gpu_validation_rejects_whitespace_and_control_chars() {
        for bad in ["   ", "Intel\nUHD", "Intel\rUHD", "Intel\0UHD"] {
            let s = Settings {
                vdd_gpu: Some(bad.into()),
                ..Default::default()
            };
            assert!(validate(&s).is_err(), "expected {bad:?} to fail validation");
        }
    }

    #[test]
    fn vdd_xml_populates_and_escapes_friendlyname() {
        let xml_default = render_vdd_settings_xml(DisplayResolution::default(), 120, None);
        assert!(xml_default.contains("<friendlyname>default</friendlyname>"));

        let xml_gpu = render_vdd_settings_xml(
            DisplayResolution::default(),
            120,
            Some("Intel(R) UHD & Iris <Xe> \"Pro\" '1'"),
        );
        assert!(xml_gpu.contains(
            "<friendlyname>Intel(R) UHD &amp; Iris &lt;Xe&gt; &quot;Pro&quot; &apos;1&apos;</friendlyname>"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn resolve_vdd_gpu_against_matches_or_falls_back() {
        let adapters = [
            penflow_core::GpuAdapterInfo {
                name: "Intel(R) UHD Graphics".into(),
                vendor_id: 0x8086,
                device_id: 0x46a6,
                dedicated_vram_bytes: 128 << 20,
                kind: penflow_core::GpuKind::Integrated,
            },
            penflow_core::GpuAdapterInfo {
                name: "NVIDIA GeForce RTX 4060 Laptop GPU".into(),
                vendor_id: 0x10de,
                device_id: 0x28e0,
                dedicated_vram_bytes: 8 << 30,
                kind: penflow_core::GpuKind::Discrete,
            },
        ];

        assert_eq!(resolve_vdd_gpu_against(None, &adapters), None);
        assert_eq!(resolve_vdd_gpu_against(Some("default"), &adapters), None);
        assert_eq!(
            resolve_vdd_gpu_against(Some("Intel(R) UHD Graphics"), &adapters).as_deref(),
            Some("Intel(R) UHD Graphics")
        );
        assert_eq!(
            resolve_vdd_gpu_against(Some("intel(r) uhd graphics"), &adapters).as_deref(),
            Some("Intel(R) UHD Graphics")
        );
        assert_eq!(
            resolve_vdd_gpu_against(Some("AMD Radeon RX 7900 XTX"), &adapters),
            None
        );
    }

    #[test]
    fn fps_validation_rejects_out_of_range() {
        let mut s = Settings {
            fps: MIN_FPS - 1,
            ..Default::default()
        };
        assert!(validate(&s).is_err());

        s.fps = MAX_FPS + 1;
        assert!(validate(&s).is_err());

        s.fps = 75;
        validate(&s).expect("custom fps within bounds should validate");
    }

    #[test]
    fn a_bad_field_only_resets_that_field() {
        // A binding kind this version doesn't know (e.g. written by a newer
        // one), next to settings that are fine.
        let json = br#"{
            "fps": 90,
            "codec": "h264",
            "screen_off": true,
            "topology": "duplicate",
            "bindings": { "button_0": { "kind": "something_new" } }
        }"#;
        let p = parse_lenient(json);
        assert!(!p.clean);
        assert_eq!(p.reset, vec!["bindings".to_string()]);
        assert_eq!(p.settings.fps, 90);
        assert_eq!(p.settings.topology, TopologyMode::PenOnly);
        assert!(matches!(p.settings.codec, SettingsCodec::H264));
    }

    #[test]
    fn valid_settings_parse_cleanly() {
        let json = serde_json::to_vec(&Settings::default()).unwrap();
        let p = parse_lenient(&json);
        assert!(p.clean && p.reset.is_empty());
    }

    #[test]
    fn not_json_gives_defaults() {
        let p = parse_lenient(b"{ this is not json");
        assert!(!p.clean);
        assert!(p.reset.is_empty());
        assert_eq!(p.settings.fps, Settings::default().fps);
    }

    #[test]
    fn barrel_binding_round_trips_as_snake_case_kind() {
        let s = Settings {
            bindings: PenBindings {
                button_0: Binding::Barrel,
                ..Default::default()
            },
            ..Default::default()
        };
        let json = serde_json::to_vec(&s).unwrap();
        assert!(
            String::from_utf8_lossy(&json).contains(r#""kind":"barrel""#),
            "unexpected serialized JSON: {}",
            String::from_utf8_lossy(&json)
        );
        let p = parse_lenient(&json);
        assert!(p.clean, "reset fields: {:?}", p.reset);
        assert!(matches!(p.settings.bindings.button_0, Binding::Barrel));
    }

    #[test]
    fn pressure_curve_defaults_for_legacy_json_and_round_trips() {
        // Legacy settings.json without `pressure_curve` parses cleanly to linear defaults.
        let p = parse_lenient(br#"{"fps": 120}"#);
        assert!(p.clean && p.reset.is_empty());
        assert_eq!(p.settings.pressure_curve, PressureCurveSettings::default());

        let s = Settings {
            pressure_curve: PressureCurveSettings {
                x1: 0.15,
                y1: 0.45,
                x2: 0.45,
                y2: 0.85,
                input_min: 0.05,
                input_max: 0.90,
                output_min: 0.10,
                output_max: 0.95,
            },
            ..Default::default()
        };
        validate(&s).expect("custom curve should validate");
        let json = serde_json::to_vec(&s).unwrap();
        let p = parse_lenient(&json);
        assert!(p.clean, "reset fields: {:?}", p.reset);
        assert_eq!(p.settings.pressure_curve, s.pressure_curve);
    }

    #[test]
    fn pressure_curve_validation_rejects_inverted_and_oob_ranges() {
        let c = PressureCurveSettings {
            x1: 1.5,
            ..Default::default()
        };
        assert!(c.validate().is_err());

        let c = PressureCurveSettings {
            input_min: 0.6,
            input_max: 0.6,
            ..Default::default()
        };
        assert!(c.validate().is_err());

        let c = PressureCurveSettings {
            output_min: 0.8,
            output_max: 0.2,
            ..Default::default()
        };
        assert!(c.validate().is_err());
    }

    #[test]
    fn legacy_bindings_and_new_bindings_round_trip() {
        let legacy = br#"{
            "bindings": {
                "button_0": { "kind": "key_hold", "key": "Ctrl+Shift" },
                "button_1": { "kind": "mouse_button", "button": "right" },
                "button_2": { "kind": "key_tap", "key": "E" }
            }
        }"#;
        let p = parse_lenient(legacy);
        assert!(p.clean, "reset fields: {:?}", p.reset);
        assert_eq!(
            p.settings.bindings.button_0,
            Binding::Shortcut {
                keys: vec!["Ctrl".into(), "Shift".into()],
                mode: TriggerMode::Hold,
            }
        );
        assert_eq!(
            p.settings.bindings.button_1,
            Binding::Mouse {
                button: MouseButton::Right,
                mode: TriggerMode::Hold,
            }
        );
        assert_eq!(
            p.settings.bindings.button_2,
            Binding::Shortcut {
                keys: vec!["E".into()],
                mode: TriggerMode::Tap,
            }
        );

        let s = Settings {
            tilt_sensitivity: 1.65,
            bindings: PenBindings {
                button_0: Binding::Mouse {
                    button: MouseButton::X1,
                    mode: TriggerMode::Tap,
                },
                button_1: Binding::Macro {
                    macro_id: Some("macro_undo".into()),
                    steps: Vec::new(),
                },
                ..Default::default()
            },
            macros: vec![MacroDefinition {
                id: "macro_undo".into(),
                name: "Undo".into(),
                steps: vec![
                    MacroStepSetting::KeyTap {
                        keys: vec!["Ctrl".into(), "Z".into()],
                    },
                    MacroStepSetting::DelayMs { ms: 25 },
                    MacroStepSetting::MouseTap {
                        button: MouseButton::X2,
                    },
                ],
            }],
            ..Default::default()
        };
        validate(&s).expect("custom bindings and tilt should validate");
        let json = serde_json::to_vec(&s).unwrap();
        let p2 = parse_lenient(&json);
        assert!(p2.clean, "reset fields: {:?}", p2.reset);
        assert_eq!(p2.settings.bindings, s.bindings);
        assert_eq!(p2.settings.macros, s.macros);
        assert!((p2.settings.tilt_sensitivity - 1.65).abs() < 1e-6);
    }

    #[test]
    fn tilt_sensitivity_validation_rejects_out_of_range() {
        let mut s = Settings {
            tilt_sensitivity: -0.1,
            ..Default::default()
        };
        assert!(validate(&s).is_err());
        s.tilt_sensitivity = 2.1;
        assert!(validate(&s).is_err());
        s.tilt_sensitivity = f32::NAN;
        assert!(validate(&s).is_err());
    }

    #[test]
    fn legacy_screen_off_with_extend_stays_extend() {
        let legacy = br#"{"topology": "extend", "screen_off": true, "fps": 90}"#;
        let p = parse_lenient(legacy);
        assert!(p.clean, "reset fields: {:?}", p.reset);
        assert_eq!(p.settings.topology, TopologyMode::Extend);
        let resaved = serde_json::to_string(&p.settings).unwrap();
        assert!(resaved.contains(r#""topology":"extend""#));
        assert!(!resaved.contains("screen_off"));
    }

    #[test]
    fn legacy_screen_off_migrates_to_pen_only_and_omits_screen_off_on_resave() {
        let legacy = br#"{"topology": "duplicate", "screen_off": true, "fps": 90}"#;
        let p = parse_lenient(legacy);
        assert!(p.clean, "reset fields: {:?}", p.reset);
        assert_eq!(p.settings.topology, TopologyMode::PenOnly);
        assert_eq!(p.settings.fps, 90);
        let resaved = serde_json::to_string(&p.settings).unwrap();
        assert!(resaved.contains(r#""topology":"pen_only""#));
        assert!(!resaved.contains("screen_off"));
    }

    #[test]
    fn duplicate_resolution_and_target_monitor_validate() {
        let mut s = Settings {
            duplicate_resolution: DuplicateResolution::Fixed {
                width: 1921,
                height: 1200,
            },
            ..Default::default()
        };
        assert!(validate(&s).is_err());
        s.duplicate_resolution = DuplicateResolution::Fixed {
            width: 1920,
            height: 1200,
        };
        s.target_monitor = Some("   ".into());
        assert!(validate(&s).is_err());
        s.target_monitor = Some(r"\\.\DISPLAY1".into());
        validate(&s).expect("valid duplicate_resolution and target_monitor");
    }

    #[test]
    fn duplicate_resolution_variants_round_trip_as_tagged_json() {
        assert_eq!(
            Settings::default().duplicate_resolution,
            DuplicateResolution::MatchExtend
        );

        // Missing field in older settings.json defaults cleanly to MatchExtend.
        let omitted = parse_lenient(br#"{"fps": 90}"#);
        assert!(omitted.clean && omitted.reset.is_empty());
        assert_eq!(
            omitted.settings.duplicate_resolution,
            DuplicateResolution::MatchExtend
        );

        let cases = [
            (
                DuplicateResolution::MatchExtend,
                serde_json::json!({ "mode": "match_extend" }),
            ),
            (
                DuplicateResolution::Native,
                serde_json::json!({ "mode": "native" }),
            ),
            (
                DuplicateResolution::Fixed {
                    width: 1650,
                    height: 1080,
                },
                serde_json::json!({ "mode": "fixed", "width": 1650, "height": 1080 }),
            ),
        ];

        for (variant, expected_json) in cases {
            let s = Settings {
                duplicate_resolution: variant,
                ..Default::default()
            };
            validate(&s).expect("variant should validate");

            let val = serde_json::to_value(&s).unwrap();
            assert_eq!(val["duplicate_resolution"], expected_json);

            let bytes = serde_json::to_vec(&s).unwrap();
            let parsed = parse_lenient(&bytes);
            assert!(parsed.clean, "reset fields: {:?}", parsed.reset);
            assert_eq!(parsed.settings.duplicate_resolution, variant);
        }
    }

    #[test]
    fn legacy_duplicate_resolution_migrates_to_fixed_and_resaves_tagged() {
        let legacy = br#"{
            "fps": 90,
            "duplicate_resolution": { "width": 1920, "height": 1200 }
        }"#;
        let p = parse_lenient(legacy);
        assert!(p.clean, "reset fields: {:?}", p.reset);
        assert_eq!(p.settings.fps, 90);
        assert_eq!(
            p.settings.duplicate_resolution,
            DuplicateResolution::Fixed {
                width: 1920,
                height: 1200,
            }
        );

        let resaved = serde_json::to_value(&p.settings).unwrap();
        assert_eq!(
            resaved["duplicate_resolution"],
            serde_json::json!({ "mode": "fixed", "width": 1920, "height": 1200 })
        );
    }

    #[test]
    fn invalid_duplicate_resolution_resets_only_that_field_leniently() {
        let bad_payloads: &[&[u8]] = &[
            // Unknown tagged mode
            br#"{"fps": 90, "duplicate_resolution": {"mode": "stretch"}}"#,
            // Unknown tagged mode carrying width/height (must not fall through to LegacyFixed)
            br#"{"fps": 90, "duplicate_resolution": {"mode": "stretch", "width": 1920, "height": 1200}}"#,
            // Tagged fixed missing dimensions
            br#"{"fps": 90, "duplicate_resolution": {"mode": "fixed"}}"#,
            // Partial legacy object missing height
            br#"{"fps": 90, "duplicate_resolution": {"width": 1920}}"#,
            // Legacy object with unexpected extra field
            br#"{"fps": 90, "duplicate_resolution": {"width": 1920, "height": 1200, "extra": true}}"#,
        ];

        for raw in bad_payloads {
            let p = parse_lenient(raw);
            assert!(
                !p.clean,
                "expected lenient reset for {}",
                String::from_utf8_lossy(raw)
            );
            assert_eq!(p.reset, vec!["duplicate_resolution".to_string()]);
            assert_eq!(p.settings.fps, 90);
            assert_eq!(
                p.settings.duplicate_resolution,
                DuplicateResolution::MatchExtend
            );
        }
    }

    #[test]
    fn duplicate_resolution_validation_checks_variants_and_bounds() {
        assert!(DuplicateResolution::MatchExtend.validate().is_ok());
        assert!(DuplicateResolution::Native.validate().is_ok());
        assert!(DuplicateResolution::Fixed {
            width: MIN_VDD_WIDTH,
            height: MIN_VDD_HEIGHT,
        }
        .validate()
        .is_ok());
        assert!(DuplicateResolution::Fixed {
            width: MAX_VDD_WIDTH,
            height: MAX_VDD_HEIGHT,
        }
        .validate()
        .is_ok());

        let invalid = [
            DuplicateResolution::Fixed {
                width: 1920,
                height: 1201,
            },
            DuplicateResolution::Fixed {
                width: MIN_VDD_WIDTH - 2,
                height: 1200,
            },
            DuplicateResolution::Fixed {
                width: MAX_VDD_WIDTH + 2,
                height: 1200,
            },
            DuplicateResolution::Fixed {
                width: 1920,
                height: MIN_VDD_HEIGHT - 2,
            },
            DuplicateResolution::Fixed {
                width: 1920,
                height: MAX_VDD_HEIGHT + 2,
            },
        ];

        for bad in invalid {
            let s = Settings {
                duplicate_resolution: bad,
                ..Default::default()
            };
            assert!(validate(&s).is_err(), "expected {bad:?} to fail validation");
        }
    }

    #[test]
    fn concurrent_saves_do_not_collide_on_tmp_file() {
        let dir = std::env::temp_dir().join(format!("penflow-save-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");

        const GUI_THREADS: usize = 4;
        const WINP_THREADS: usize = 4;
        const ITERS: usize = 8;
        let barrier = Arc::new(std::sync::Barrier::new(GUI_THREADS + WINP_THREADS));
        let shared: SharedSettings = Arc::new(RwLock::new(Settings::default()));
        let modes = [
            TopologyMode::Extend,
            TopologyMode::Duplicate,
            TopologyMode::PenOnly,
        ];

        let mut handles = Vec::with_capacity(GUI_THREADS + WINP_THREADS);

        for tid in 0..GUI_THREADS {
            let barrier = Arc::clone(&barrier);
            let shared = Arc::clone(&shared);
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..ITERS {
                    let next_fps = 60 + ((tid * ITERS + i) as u32 % 60);
                    let next_touch = (tid + i) % 2 == 0;
                    save_and_commit_to_path(
                        &path,
                        &shared,
                        |cur| {
                            let mut next = cur.clone();
                            next.fps = next_fps;
                            next.disable_touch = next_touch;
                            next
                        },
                        |cur, mut written| {
                            // Mirror main.rs::save_settings: preserve authoritative topology.
                            written.topology = cur.topology;
                            *cur = written;
                        },
                    )
                    .expect("concurrent save_and_commit should succeed");
                }
            }));
        }

        for tid in 0..WINP_THREADS {
            let barrier = Arc::clone(&barrier);
            let shared = Arc::clone(&shared);
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for i in 0..ITERS {
                    let next_mode = modes[(tid + i) % modes.len()];
                    {
                        let mut cur = shared.write().expect("settings poisoned");
                        cur.topology = next_mode;
                    }
                    save_shared_to_path(&path, &shared)
                        .expect("concurrent save_shared should succeed");
                }
            }));
        }

        for h in handles {
            h.join().expect("saver thread panicked");
        }

        let bytes = std::fs::read(&path).expect("settings.json should exist");
        let parsed = parse_lenient(&bytes);
        assert!(parsed.clean && parsed.reset.is_empty());
        assert!(!path.with_extension("json.tmp").exists());

        let final_mem = shared.read().expect("settings poisoned").clone();
        assert_eq!(
            serde_json::to_value(&parsed.settings).unwrap(),
            serde_json::to_value(&final_mem).unwrap(),
            "disk snapshot must converge with final in-memory SharedSettings"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_commit_and_save_shared_preserve_concurrent_updates() {
        let dir = std::env::temp_dir().join(format!("penflow-save-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        let shared: SharedSettings = Arc::new(RwLock::new(Settings::default()));

        for iter in 0..10u32 {
            let target_fps = 60 + iter;
            let target_mode = match iter % 3 {
                0 => TopologyMode::Duplicate,
                1 => TopologyMode::PenOnly,
                _ => TopologyMode::Extend,
            };

            let (tx, rx) = std::sync::mpsc::channel();
            let shared_winp = Arc::clone(&shared);
            let path_winp = path.clone();
            let winp = std::thread::spawn(move || {
                rx.recv().unwrap();
                {
                    let mut cur = shared_winp.write().expect("settings poisoned");
                    cur.topology = target_mode;
                }
                save_shared_to_path(&path_winp, &shared_winp)
                    .expect("win+p save_shared should succeed")
            });

            save_and_commit_to_path(
                &path,
                &shared,
                |cur| {
                    let mut next = cur.clone();
                    next.fps = target_fps;
                    let _ = tx.send(());
                    next
                },
                |cur, mut written| {
                    written.topology = cur.topology;
                    *cur = written;
                },
            )
            .expect("gui save_and_commit should succeed");

            winp.join().expect("win+p thread panicked");

            let mem = shared.read().expect("settings poisoned").clone();
            let bytes = std::fs::read(&path).expect("settings.json should exist");
            let disk = parse_lenient(&bytes).settings;

            assert_eq!(mem.fps, target_fps);
            assert_eq!(mem.topology, target_mode);
            assert_eq!(disk.fps, target_fps);
            assert_eq!(disk.topology, target_mode);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_commit_leaves_shared_unchanged_on_io_error() {
        let dir = std::env::temp_dir().join(format!("penflow-save-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // A regular file as the parent path guarantees create_dir_all / File::create fails.
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"block").unwrap();
        let bad_path = blocker.join("settings.json");

        let shared: SharedSettings = Arc::new(RwLock::new(Settings::default()));
        let mut commit_called = false;
        let res = save_and_commit_to_path(
            &bad_path,
            &shared,
            |cur| {
                let mut next = cur.clone();
                next.fps = 60;
                next
            },
            |cur, written| {
                commit_called = true;
                *cur = written;
            },
        );

        assert!(res.is_err(), "writing beneath a regular file must fail");
        assert!(!commit_called, "commit must not run when disk write fails");
        assert_eq!(
            shared.read().expect("settings poisoned").fps,
            Settings::default().fps
        );
        assert!(save_shared_to_path(&bad_path, &shared).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
