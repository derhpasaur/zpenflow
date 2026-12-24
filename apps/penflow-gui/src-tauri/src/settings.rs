//! Persistent user settings for the Penflow GUI.
//!
//! Stored at `%APPDATA%/Penflow/settings.json`. Read once at app startup,
//! mutated via the `save_settings` Tauri command, and re-read by the
//! `Service` whenever it accepts a new connection so changes take effect
//! on the next session without requiring a restart.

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
    /// Maximum aspect-fit GPU downscale resolution used in `Duplicate` mode.
    #[serde(default = "default_duplicate_resolution")]
    pub duplicate_resolution: DisplayResolution,
    /// Optional physical monitor GDI device name (e.g. `\\.\DISPLAY1`) for
    /// `Duplicate` and `PenOnly` modes. `None` defaults to the primary monitor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_monitor: Option<String>,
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

fn default_duplicate_resolution() -> DisplayResolution {
    DisplayResolution {
        width: 1920,
        height: 1200,
    }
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
            duplicate_resolution: default_duplicate_resolution(),
            target_monitor: None,
            disable_touch: false,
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
    50_000_000
}
fn default_fps() -> u32 {
    120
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
                "VDD width must be between {MIN_VDD_WIDTH} and {MAX_VDD_WIDTH}"
            ));
        }
        if !(MIN_VDD_HEIGHT..=MAX_VDD_HEIGHT).contains(&self.height) {
            return Err(format!(
                "VDD height must be between {MIN_VDD_HEIGHT} and {MAX_VDD_HEIGHT}"
            ));
        }
        if self.width % 2 != 0 || self.height % 2 != 0 {
            return Err("VDD width and height must be even numbers".into());
        }
        Ok(())
    }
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
    if let Some(ref dev) = s.target_monitor {
        if dev.trim().is_empty() {
            return Err("target_monitor must not be empty".into());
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
        // Krita-friendly defaults: hold Ctrl on barrel-1 (color picker),
        // hold Shift on barrel-2 (line straighten), tap E on tertiary
        // (eraser toggle).
        Self {
            button_0: Binding::Shortcut {
                keys: vec!["Ctrl".into()],
                mode: TriggerMode::Hold,
            },
            button_1: Binding::Shortcut {
                keys: vec!["Shift".into()],
                mode: TriggerMode::Hold,
            },
            button_2: Binding::Shortcut {
                keys: vec!["E".into()],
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
    EraserToggle,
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
    EraserToggle,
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
            RawBinding::EraserToggle => Binding::EraserToggle,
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
/// directory is created on demand by `save`.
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

/// Atomically replace the settings file. Writes to a sibling tempfile
/// then renames into place — never leaves a half-written JSON if the
/// process is killed mid-write.
pub fn save(s: &Settings) -> std::io::Result<()> {
    let path = settings_path();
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
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn installed_vdd_settings_path() -> PathBuf {
    PathBuf::from(r"C:\VirtualDisplayDriver\vdd_settings.xml")
}

pub fn write_installed_vdd_settings(s: &Settings) -> std::io::Result<()> {
    write_vdd_settings_file(&installed_vdd_settings_path(), s, true)
}

pub fn write_vdd_settings_file(
    path: &std::path::Path,
    s: &Settings,
    create_parent: bool,
) -> std::io::Result<()> {
    validate(s).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    if create_parent {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let xml = render_vdd_settings_xml(s.vdd_resolution);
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

fn render_vdd_settings_xml(resolution: DisplayResolution) -> String {
    format!(
        r#"<?xml version='1.0' encoding='utf-8'?>
<!--
  Penflow VDD configuration.

  This installed copy is generated from the GUI's virtual-display
  resolution setting. The checked-in template defaults to 2880x1800 for
  the MovinkPad Pro 14, but users can choose another even width/height
  and the next VDD enable cycle will publish that mode.
-->
<vdd_settings>
    <monitors>
        <count>1</count>
    </monitors>
    <gpu>
        <friendlyname>default</friendlyname>
    </gpu>
    <global>
        <g_refresh_rate>60</g_refresh_rate>
        <g_refresh_rate>120</g_refresh_rate>
    </global>
    <resolutions>
        <resolution>
            <width>{}</width>
            <height>{}</height>
            <refresh_rate>120</refresh_rate>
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

        let r = write_vdd_settings_file(&link.join("vdd_settings.xml"), &Settings::default(), true);
        let leaked = target.join("vdd_settings.xml").exists();
        let _ = std::fs::remove_dir(&link);
        let _ = std::fs::remove_dir_all(&root);
        assert!(r.is_err(), "wrote through the junction");
        assert!(!leaked, "file appeared in the junction's target");

        // A plain folder still works.
        let plain = std::env::temp_dir().join(format!("penflow-plain-{}", std::process::id()));
        write_vdd_settings_file(&plain.join("vdd_settings.xml"), &Settings::default(), true)
            .unwrap();
        let _ = std::fs::remove_dir_all(&plain);
    }

    #[test]
    fn vdd_xml_uses_selected_resolution() {
        let xml = render_vdd_settings_xml(DisplayResolution {
            width: 1920,
            height: 1200,
        });
        assert!(xml.contains("<width>1920</width>"));
        assert!(xml.contains("<height>1200</height>"));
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
            duplicate_resolution: DisplayResolution {
                width: 1921,
                height: 1200,
            },
            ..Default::default()
        };
        assert!(validate(&s).is_err());
        s.duplicate_resolution = DisplayResolution {
            width: 1920,
            height: 1200,
        };
        s.target_monitor = Some("   ".into());
        assert!(validate(&s).is_err());
        s.target_monitor = Some(r"\\.\DISPLAY1".into());
        validate(&s).expect("valid duplicate_resolution and target_monitor");
    }
}
