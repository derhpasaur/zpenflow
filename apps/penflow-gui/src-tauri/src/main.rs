// `windows_subsystem = "windows"` hides the spawned console on release
// builds. Debug builds keep the console attached so server logs are
// visible while developing.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod os;
mod retry;
mod service;
mod settings;
mod single_instance;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, RwLock};

use tauri::{
    menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, WindowEvent,
};

use crate::service::{Service, ServiceState};
use crate::settings::{PressureCurveSettings, Settings, SharedSettings, ThemePreference};

fn theme_to_u8(theme: ThemePreference) -> u8 {
    match theme {
        ThemePreference::System => 0,
        ThemePreference::Light => 1,
        ThemePreference::Dark => 2,
    }
}

struct AppState {
    settings: SharedSettings,
    service: Arc<Service>,
    system_is_dark: AtomicBool,
    active_theme: AtomicU8,
    /// Serializes fast `settings.json` commits (`save_settings` and `set_topology`).
    save_lock: tokio::sync::Mutex<()>,
    /// Serializes slow OS side effects (`apply_os_settings`: Task Scheduler / UAC / VDD XML)
    /// independently of `save_lock` so `set_topology` is never starved.
    os_sync_lock: tokio::sync::Mutex<()>,
}

fn resolve_os_is_dark(window: &tauri::WebviewWindow) -> bool {
    read_os_theme_is_dark().unwrap_or_else(|| matches!(window.theme(), Ok(tauri::Theme::Dark)))
}

/// Apply the requested light/dark/system theme to the main Tauri window
/// (Win32 titlebar + WebView2 `prefers-color-scheme`). Returns whether
/// the resolved appearance is dark.
fn apply_window_theme(
    window: &tauri::WebviewWindow,
    state: &AppState,
    theme: ThemePreference,
) -> bool {
    // Store active_theme before calling set_theme so any synchronous
    // WindowEvent::ThemeChanged triggered by an override is ignored.
    state
        .active_theme
        .store(theme_to_u8(theme), Ordering::Relaxed);
    let target = match theme {
        ThemePreference::System => None,
        ThemePreference::Light => Some(tauri::Theme::Light),
        ThemePreference::Dark => Some(tauri::Theme::Dark),
    };
    let _ = window.set_theme(target);
    match theme {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => {
            let is_dark = resolve_os_is_dark(window);
            state.system_is_dark.store(is_dark, Ordering::Relaxed);
            is_dark
        }
    }
}

#[tauri::command]
fn get_settings(state: tauri::State<'_, AppState>) -> Settings {
    state.settings.read().expect("settings poisoned").clone()
}

/// The tray menu's items, kept to relabel them when the language changes.
struct TrayItems {
    show: tauri::menu::MenuItem<tauri::Wry>,
    quit: tauri::menu::MenuItem<tauri::Wry>,
}

/// Tray menu labels: (show, quit).
fn tray_labels(chinese: bool) -> (&'static str, &'static str) {
    if chinese {
        ("显示 Penflow", "退出 Penflow")
    } else {
        ("Show Penflow", "Quit Penflow")
    }
}

/// Whether Windows' display language is Chinese (for `language: system`).
#[tauri::command]
fn system_language_is_chinese() -> bool {
    settings::system_language_is_chinese()
}

/// Whether the OS currently prefers dark mode (for `theme: system`).
#[tauri::command]
fn system_theme_is_dark(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> bool {
    let is_dark = read_os_theme_is_dark()
        .or_else(|| {
            (state.active_theme.load(Ordering::Relaxed) == theme_to_u8(ThemePreference::System))
                .then(|| {
                    app.get_webview_window("main")
                        .map(|w| matches!(w.theme(), Ok(tauri::Theme::Dark)))
                })
                .flatten()
        })
        .unwrap_or_else(|| state.system_is_dark.load(Ordering::Relaxed));
    state.system_is_dark.store(is_dark, Ordering::Relaxed);
    is_dark
}

/// Immediately apply a theme preference to the native window.
#[tauri::command]
fn set_window_theme(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    theme: ThemePreference,
) {
    if let Some(window) = app.get_webview_window("main") {
        let is_dark = apply_window_theme(&window, &state, theme);
        if theme == ThemePreference::System {
            let _ = app.emit("system-theme-changed", is_dark);
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn accent_abgr_to_hex(abgr: u32) -> String {
    let r = (abgr & 0xff) as u8;
    let g = ((abgr >> 8) & 0xff) as u8;
    let b = ((abgr >> 16) & 0xff) as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(any(target_os = "windows", test))]
fn colorization_argb_to_hex(argb: u32) -> String {
    let r = ((argb >> 16) & 0xff) as u8;
    let g = ((argb >> 8) & 0xff) as u8;
    let b = (argb & 0xff) as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(target_os = "windows")]
fn read_hkcu_dword(
    subkey: windows::core::PCWSTR,
    value_name: windows::core::PCWSTR,
) -> Option<u32> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let mut value: u32 = 0;
    let mut len: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value_name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut len),
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

#[cfg(target_os = "windows")]
fn read_os_theme_is_dark() -> Option<bool> {
    use windows::core::w;

    read_hkcu_dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("AppsUseLightTheme"),
    )
    .map(|v| v == 0)
}

#[cfg(not(target_os = "windows"))]
fn read_os_theme_is_dark() -> Option<bool> {
    None
}

#[cfg(target_os = "windows")]
fn read_system_accent_color() -> Option<String> {
    use windows::core::w;

    let dwm = w!(r"Software\Microsoft\Windows\DWM");
    if let Some(abgr) = read_hkcu_dword(dwm, w!("AccentColor")) {
        return Some(accent_abgr_to_hex(abgr));
    }
    read_hkcu_dword(dwm, w!("ColorizationColor")).map(colorization_argb_to_hex)
}

#[cfg(not(target_os = "windows"))]
fn read_system_accent_color() -> Option<String> {
    None
}

/// Watch `HKCU\Software\Microsoft\Windows\DWM` for live Windows accent color
/// changes and push `#rrggbb` updates to the frontend.
#[cfg(target_os = "windows")]
fn spawn_accent_watcher(app: tauri::AppHandle) {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY,
        KEY_QUERY_VALUE, REG_NOTIFY_CHANGE_LAST_SET,
    };

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }

    let _ = std::thread::Builder::new()
        .name("penflow-accent-watch".into())
        .spawn(move || {
            let mut hkey = HKEY::default();
            let status = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    w!(r"Software\Microsoft\Windows\DWM"),
                    Some(0),
                    KEY_NOTIFY | KEY_QUERY_VALUE,
                    &mut hkey,
                )
            };
            if status != ERROR_SUCCESS {
                eprintln!("[gui] DWM accent watch unavailable ({status:?})");
                return;
            }
            let guard = RegKeyGuard(hkey);
            let mut last = read_system_accent_color();

            loop {
                let wait = unsafe {
                    RegNotifyChangeKeyValue(guard.0, false, REG_NOTIFY_CHANGE_LAST_SET, None, false)
                };
                if wait != ERROR_SUCCESS {
                    eprintln!("[gui] DWM accent watch stopped ({wait:?})");
                    break;
                }
                let next = read_system_accent_color();
                if next != last {
                    last = next.clone();
                    let _ = app.emit("system-accent-changed", next);
                }
            }
        });
}

/// Windows' current `#rrggbb` accent color (from `HKCU\Software\Microsoft\Windows\DWM`).
#[tauri::command]
fn system_accent_color() -> Option<String> {
    read_system_accent_color()
}

/// Open %APPDATA%\Penflow\logs in Explorer.
#[tauri::command]
fn open_log_folder() -> Result<(), String> {
    let dir = penflow_server::logfile::default_dir().ok_or("APPDATA is not set")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer.exe")
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OsSyncPlan {
    /// Touch HKCU Run / Task Scheduler only when `autostart` or `run_as_admin` changed.
    sync_startup: bool,
    /// Probe VDD and rewrite `vdd_settings.xml` only when `vdd_resolution` or `fps` changed.
    sync_vdd_xml: bool,
}

fn plan_os_sync(prev: &Settings, new: &Settings) -> OsSyncPlan {
    OsSyncPlan {
        sync_startup: prev.autostart != new.autostart || prev.run_as_admin != new.run_as_admin,
        sync_vdd_xml: prev.vdd_resolution != new.vdd_resolution
            || prev.fps != new.fps
            || prev.vdd_gpu != new.vdd_gpu,
    }
}

/// Merge a full settings snapshot from the webview onto the current
/// authoritative settings, preserving `topology` (which is mutated
/// exclusively via `set_topology` and external Windows CCD / Win+P sync).
fn merge_webview_settings(cur: &Settings, incoming: &Settings) -> Settings {
    let mut merged = incoming.clone();
    merged.topology = cur.topology;
    merged
}

/// Whether changing `cur` to `new` alters a session-scoped field that
/// requires restarting an idle `Listening` service (mirrors
/// `sessionParamsSignature` in `App.jsx`).
fn needs_idle_restart(cur: &Settings, new: &Settings) -> bool {
    cur.vdd_resolution != new.vdd_resolution
        || cur.duplicate_resolution != new.duplicate_resolution
        || cur.target_monitor != new.target_monitor
        || cur.vdd_gpu != new.vdd_gpu
        || cur.bitrate_bps != new.bitrate_bps
        || cur.fps != new.fps
        || cur.codec != new.codec
        || cur.hud_enabled != new.hud_enabled
}

/// Runs off the UI thread: creating or deleting the admin task can wait
/// on a UAC prompt. The OS side effects go first, so a failure (UAC
/// declined) leaves the saved settings matching what the OS does.
#[tauri::command]
async fn save_settings(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    new: Settings,
) -> Result<(), String> {
    settings::validate(&new)?;

    // Run slow OS side effects (UAC / Task Scheduler / VDD XML) under
    // `os_sync_lock` rather than `save_lock` so `set_topology` is never
    // starved behind `apply_os_settings`.
    // Lock order: `os_sync_lock` -> `save_lock` -> `SAVE_FILE_LOCK` -> `SharedSettings`.
    let may_need_os_sync = {
        let cur = state.settings.read().expect("settings poisoned");
        let plan = plan_os_sync(&cur, &new);
        plan.sync_startup || plan.sync_vdd_xml
    };
    let _os_guard = if may_need_os_sync {
        let guard = state.os_sync_lock.lock().await;
        let (merged_for_os, os_plan) = {
            let cur = state.settings.read().expect("settings poisoned");
            let merged = merge_webview_settings(&cur, &new);
            let plan = plan_os_sync(&cur, &merged);
            (merged, plan)
        };
        if os_plan.sync_startup || os_plan.sync_vdd_xml {
            tokio::task::spawn_blocking(move || apply_os_settings(&merged_for_os, os_plan))
                .await
                .map_err(|e| format!("join error: {e}"))??;
        }
        Some(guard)
    } else {
        None
    };

    let _save_guard = state.save_lock.lock().await;
    let merged = {
        let cur = state.settings.read().expect("settings poisoned");
        merge_webview_settings(&cur, &new)
    };
    let settings_cell = Arc::clone(&state.settings);
    let (committed, old_language, old_theme, live_touch_changed, idle_restart_needed) =
        tokio::task::spawn_blocking(move || -> Result<_, String> {
            settings::save_and_commit(
                &settings_cell,
                |cur| merge_webview_settings(cur, &merged),
                |cur, to_disk| {
                    let idle_restart = needs_idle_restart(cur, &to_disk);
                    let touch_changed = cur.disable_touch != to_disk.disable_touch;
                    let old_lang = cur.language;
                    let old_theme = cur.theme;
                    // Re-preserve `cur.topology` in case a Win+P `TopologyChanged`
                    // arrived while the file write was in flight.
                    let next = merge_webview_settings(cur, &to_disk);
                    *cur = next.clone();
                    (next, old_lang, old_theme, touch_changed, idle_restart)
                },
            )
            .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("join error: {e}"))??;

    state
        .service
        .update_pressure_curve(committed.pressure_curve.to_core());
    state
        .service
        .update_pen_profile(crate::service::build_pen_profile(&committed));
    if live_touch_changed {
        state.service.update_disable_touch(committed.disable_touch);
    }
    drop(_save_guard);
    drop(_os_guard);

    if committed.language != old_language {
        let app_for_tray = app.clone();
        let is_zh = committed.language.is_chinese();
        let _ = app.run_on_main_thread(move || {
            if let Some(items) = app_for_tray.try_state::<TrayItems>() {
                let (show, quit) = tray_labels(is_zh);
                let _ = items.show.set_text(show);
                let _ = items.quit.set_text(quit);
            }
        });
    }
    if committed.theme != old_theme {
        let app_for_theme = app.clone();
        let next_theme = committed.theme;
        let _ = app.run_on_main_thread(move || {
            if let Some(window) = app_for_theme.get_webview_window("main") {
                let st = app_for_theme.state::<AppState>();
                let is_dark = apply_window_theme(&window, &st, next_theme);
                if next_theme == ThemePreference::System {
                    let _ = app_for_theme.emit("system-theme-changed", is_dark);
                }
            }
        });
    }
    if idle_restart_needed {
        if let Err(e) = state.service.restart_if_listening().await {
            eprintln!("[gui] idle service restart failed: {e}");
        }
    }
    Ok(())
}

/// Persist and live-push a display topology switch without racing
/// full-settings saves. Neither OS side effects (`OsSyncPlan`) nor an idle
/// `Listening` restart are needed: `Session::run` resolves the latest
/// `topology_watch` value on connect, and active sessions switch live.
#[tauri::command]
async fn set_topology(
    mode: settings::TopologyMode,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let _save_guard = state.save_lock.lock().await;
    {
        let cur = state.settings.read().expect("settings poisoned");
        if cur.topology == mode {
            state.service.update_topology(mode);
            return Ok(());
        }
    }
    let settings_cell = Arc::clone(&state.settings);
    tokio::task::spawn_blocking(move || {
        settings::save_and_commit(
            &settings_cell,
            |cur| {
                let mut next = cur.clone();
                next.topology = mode;
                next
            },
            |cur, _| {
                cur.topology = mode;
            },
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("join error: {e}"))??;
    state.service.update_topology(mode);
    Ok(())
}

/// Apply a pressure curve live to any active session without touching
/// `settings.json` or OS state. Called as the user drags curve handles or
/// deadzone sliders in the GUI; closing without saving restores the saved
/// curve via the same command.
#[tauri::command]
fn preview_pressure_curve(
    state: tauri::State<'_, AppState>,
    curve: PressureCurveSettings,
) -> Result<(), String> {
    curve.validate()?;
    state.service.update_pressure_curve(curve.to_core());
    Ok(())
}

/// Apply tilt sensitivity live to any active session while dragging the
/// slider in the GUI, without touching `settings.json`.
#[tauri::command]
fn preview_tilt_sensitivity(
    state: tauri::State<'_, AppState>,
    tilt_sensitivity: f32,
) -> Result<(), String> {
    if !tilt_sensitivity.is_finite() || !(0.0..=2.0).contains(&tilt_sensitivity) {
        return Err("tilt_sensitivity must be between 0.0 and 2.0".into());
    }
    let mut s = state.settings.read().expect("settings poisoned").clone();
    s.tilt_sensitivity = tilt_sensitivity;
    state
        .service
        .update_pen_profile(crate::service::build_pen_profile(&s));
    Ok(())
}

/// Apply the settings that live in the OS rather than in the settings
/// file. Each side effect is gated by `plan` so unrelated saves skip
/// Registry, Task Scheduler, and SetupAPI/VDD XML work.
fn apply_os_settings(new: &Settings, plan: OsSyncPlan) -> Result<(), String> {
    if plan.sync_startup {
        // The (run_as_admin × autostart) matrix:
        //
        //   run_as_admin | autostart || HKCU Run | Scheduled task (RL=HIGHEST)
        //   -------------+-----------++---------+----------------------------
        //   false        | false     || none    | absent
        //   false        | true      || present | absent
        //   true         | false     || none    | present (no logon trigger)
        //   true         | true      || none    | present (ONLOGON trigger)
        //
        // The scheduled task variant is what makes "no UAC on subsequent
        // launches" possible: HIGHEST run-level tasks bypass the consent
        // dialog when triggered. Cost: one UAC at task-create time.
        //
        // Outside Program Files (portable copy, dev build) there is no task:
        // run_as_admin then elevates through UAC on each launch, and
        // autostart uses the Run key.
        let task_allowed = os::admin_task_allowed();
        if uses_admin_task(new, task_allowed) {
            // Drop any HKCU Run autostart — the task replaces it. Doing
            // this first means a failure to set up the task leaves the
            // user without a duplicate launcher.
            os::set_autostart(false).map_err(|e| format!("autostart cleanup failed: {e}"))?;
            os::create_admin_task(new.autostart)
                .map_err(|e| format!("admin task create failed: {e}"))?;
        } else {
            // Tear down any leftover scheduled task (one UAC if currently
            // unelevated and the task exists; no-op if absent).
            os::delete_admin_task().map_err(|e| format!("admin task delete failed: {e}"))?;
            os::set_autostart(wants_run_key(new, task_allowed))
                .map_err(|e| format!("autostart toggle failed: {e}"))?;
        }
    }

    if plan.sync_vdd_xml {
        // The bundled VDD reads its settings file on its next enable, so a
        // saved resolution takes effect on the next tablet connection.
        if matches!(penflow_server::VddController::detect(), Ok(Some(_))) {
            let resolved_gpu = settings::resolve_installed_vdd_gpu(new.vdd_gpu.as_deref());
            settings::write_installed_vdd_settings(new, resolved_gpu.as_deref())
                .map_err(|e| format!("VDD settings write failed: {e}"))?;
        }
    }

    Ok(())
}

#[tauri::command]
async fn get_status(state: tauri::State<'_, AppState>) -> Result<ServiceState, String> {
    Ok(state.service.current_state().await)
}

#[tauri::command]
async fn start_service(state: tauri::State<'_, AppState>) -> Result<(), String> {
    state.service.start().await
}

#[tauri::command]
async fn stop_service(state: tauri::State<'_, AppState>) -> Result<(), String> {
    state.service.stop().await
}

#[tauri::command]
fn is_elevated() -> bool {
    os::is_elevated()
}

/// Returns true if a Virtual Display Driver is currently installed and
/// detectable by SetupAPI. The GUI uses this to decide whether to show
/// the "Install VDD" banner.
#[tauri::command]
async fn is_vdd_installed() -> bool {
    tokio::task::spawn_blocking(|| matches!(penflow_server::VddController::detect(), Ok(Some(_))))
        .await
        .unwrap_or(false)
}

#[derive(Clone, Debug, serde::Serialize)]
struct MonitorChoice {
    device_name: String,
    width: u32,
    height: u32,
    is_primary: bool,
}

#[tauri::command]
async fn list_monitors() -> Result<Vec<MonitorChoice>, String> {
    tokio::task::spawn_blocking(|| {
        // When the VDD is active in Extend mode, MttVDD can enumerate in DXGI
        // with `looks_virtual == false` on a generic `\\.\DISPLAYn` name.
        // Only exclude `VddTopology::Extended` (never `Cloned`, which shares a
        // physical monitor's GDI name).
        let extended_vdd_gdi = match penflow_server::vdd::query_vdd_topology() {
            Ok(Some(penflow_server::vdd::VddTopology::Extended { gdi_device_name })) => {
                let trimmed = gdi_device_name.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            _ => None,
        };

        penflow_core::Engine::list_monitors()
            .map(|ms| {
                ms.into_iter()
                    .filter(|m| {
                        m.attached_to_desktop
                            && !m.adapter_is_software
                            && !m.looks_virtual
                            && !extended_vdd_gdi
                                .as_deref()
                                .is_some_and(|vdd| m.device_name.trim().eq_ignore_ascii_case(vdd))
                    })
                    .map(|m| MonitorChoice {
                        device_name: m.device_name,
                        width: m.width,
                        height: m.height,
                        is_primary: m.desktop_coords.0 == 0 && m.desktop_coords.1 == 0,
                    })
                    .collect()
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("join error: {e}"))?
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum GpuKindChoice {
    Integrated,
    Discrete,
    Unknown,
}

impl From<penflow_core::GpuKind> for GpuKindChoice {
    fn from(kind: penflow_core::GpuKind) -> Self {
        match kind {
            penflow_core::GpuKind::Integrated => Self::Integrated,
            penflow_core::GpuKind::Discrete => Self::Discrete,
            penflow_core::GpuKind::Unknown => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
struct GpuAdapterChoice {
    name: String,
    vendor_id: u32,
    device_id: u32,
    dedicated_vram_bytes: u64,
    kind: GpuKindChoice,
}

#[tauri::command]
async fn list_gpu_adapters() -> Result<Vec<GpuAdapterChoice>, String> {
    tokio::task::spawn_blocking(|| {
        penflow_core::Engine::list_gpu_adapters()
            .map(|gpus| {
                gpus.into_iter()
                    .map(|g| GpuAdapterChoice {
                        name: g.name,
                        vendor_id: g.vendor_id,
                        device_id: g.device_id,
                        dedicated_vram_bytes: g.dedicated_vram_bytes,
                        kind: g.kind.into(),
                    })
                    .collect()
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("join error: {e}"))?
}

/// Whether Penflow's VMulti virtual HID digitizer is installed and
/// reachable. The MSI installer's `PenflowInstallVmulti` custom action
/// ships this driver at install time; this probe lets the GUI surface a
/// "driver missing" banner + "Install" button when that action failed, or
/// when another tablet driver's VMulti took its place
/// ([`vmulti_other_driver`]).
#[tauri::command]
async fn is_vmulti_installed() -> bool {
    use penflow_core::inject::vmulti::{VMultiPen, VMultiPresence};
    // `presence` writes nothing, so this can run during a session.
    tokio::task::spawn_blocking(|| VMultiPen::presence() == VMultiPresence::Penflow)
        .await
        .unwrap_or(false)
}

/// The hardware ID of another tablet driver's VMulti device (Huion /
/// Gaomon), when only that one is installed. It shares the service name
/// and file name with Penflow's, so installing Penflow's replaces it: the
/// GUI explains that instead of only offering the install.
#[tauri::command]
async fn vmulti_other_driver() -> Option<String> {
    use penflow_core::inject::vmulti::{VMultiPen, VMultiPresence};
    tokio::task::spawn_blocking(|| match VMultiPen::presence() {
        VMultiPresence::Other(id) => Some(id),
        _ => None,
    })
    .await
    .unwrap_or(None)
}

/// Manually (re-)install the bundled VMulti driver with an elevated
/// devcon: `install` when there is no device node, `update` when there
/// is one. Triggers one UAC prompt. Ok(()) iff devcon exits 0.
#[tauri::command]
async fn install_vmulti(app: tauri::AppHandle) -> Result<(), String> {
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| format!("resource_dir: {e}"))?;
    let devcon = resource_dir.join("vmulti").join("devcon.exe");
    let inf = resource_dir.join("vmulti").join("vmulti.inf");
    if !devcon.exists() || !inf.exists() {
        return Err(format!(
            "bundled VMulti files not found at {} / {} — was installer/vmulti-driver populated before tauri build (fetch-vmulti.ps1)?",
            devcon.display(),
            inf.display()
        ));
    }
    let code = tokio::task::spawn_blocking(move || {
        // `install` always creates a new device node, so with one already
        // there (driver broken or stopped) it would add a second pen.
        // `update` reinstalls the driver on the existing node instead.
        let verb = match os::vmulti_node_exists(&devcon) {
            Ok(true) => "update",
            Ok(false) => "install",
            Err(e) => return Err(format!("devcon find: {e}")),
        };
        let params = format!(r#"{verb} "{}" pentablet\hid"#, inf.display());
        eprintln!("[gui] VMulti: devcon {params}");
        os::run_elevated_wait(&devcon, &params)
            .map(|code| (verb, code))
            .map_err(|e| format!("run_elevated_wait: {e}"))
    })
    .await
    .map_err(|e| format!("join error: {e}"))??;
    match code {
        (_, 0) => Ok(()),
        (verb, code) => Err(format!("devcon {verb} exited {code}")),
    }
}

/// Install the bundled VDD driver via the elevated pnputil helper.
/// Returns Ok(()) when pnputil completes successfully.
#[tauri::command]
async fn install_vdd(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| format!("resource_dir: {e}"))?;
    let inf = resource_dir.join("vdd").join("MttVDD.inf");
    if !inf.exists() {
        return Err(format!(
            "bundled VDD driver not found at {} — was the installer/vdd-driver folder populated before tauri build?",
            inf.display()
        ));
    }
    // Run the install and config write on a blocking thread so the elevated
    // helper can block on UAC + pnputil without freezing the tokio runtime.
    let s = state.settings.read().expect("settings poisoned").clone();
    tokio::task::spawn_blocking(move || {
        penflow_server::install_driver(&inf).map_err(|e| format!("install_driver: {e}"))?;
        // After install, write the GUI-selected VDD settings over the driver's
        // default install location so the next enable publishes the requested
        // resolution.
        let resolved_gpu = settings::resolve_installed_vdd_gpu(s.vdd_gpu.as_deref());
        settings::write_installed_vdd_settings(&s, resolved_gpu.as_deref())
            .map_err(|e| format!("VDD settings write failed: {e}"))
    })
    .await
    .map_err(|e| format!("join error: {e}"))?
}

/// Whether the HKCU Run entry should exist: for autostart, unless the
/// admin scheduled task's logon trigger starts Penflow instead. See the
/// table in `save_settings`.
fn wants_run_key(s: &Settings, task_allowed: bool) -> bool {
    s.autostart && !uses_admin_task(s, task_allowed)
}

/// Whether "run as administrator" is served by the no-UAC scheduled
/// task. The task runs Penflow's exe elevated on demand, so it is only
/// safe when that exe can't be swapped by a normal user process
/// (`os::admin_task_allowed`); otherwise every launch elevates through
/// a UAC prompt instead.
fn uses_admin_task(s: &Settings, task_allowed: bool) -> bool {
    s.run_as_admin && task_allowed
}

/// Restore + focus the main window after a tray click or the "Show"
/// menu item. Handles the un-minimized + hidden combo (clicking X
/// hides; if the user had also minimized first the window is both
/// minimized AND hidden).
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[tauri::command]
fn relaunch_as_admin(app: tauri::AppHandle) -> Result<(), String> {
    // Same hand-off ladder as startup: prefer the no-UAC scheduled
    // task only when allowed (Program Files) and present, falling back
    // to ShellExecuteW(runas) otherwise.
    if os::admin_task_allowed() && os::has_admin_task() {
        if let Err(e) = os::run_admin_task() {
            eprintln!("[gui] schtasks /Run failed: {e}; falling back to UAC");
            os::relaunch_elevated().map_err(|e| e.to_string())?;
        }
    } else {
        os::relaunch_elevated().map_err(|e| e.to_string())?;
    }
    // Schedule the current process to exit so the elevated copy takes
    // over. Give Tauri a tick to flush the command response first.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        app.exit(0);
    });
    Ok(())
}

/// True if any virtual-display-driver monitor is currently attached
/// to the desktop. Used at GUI startup to detect a leaked VDD from a
/// prior abnormally-terminated Penflow process or a fresh MSI install.
fn vdd_currently_attached() -> bool {
    penflow_core::Engine::list_monitors()
        .map(|ms| ms.iter().any(|m| m.attached_to_desktop && m.looks_virtual))
        .unwrap_or(false)
}

fn main() -> std::process::ExitCode {
    // VDD helper sub-mode: when `VddController::enable()` re-launches us
    // elevated via `ShellExecuteW("runas", current_exe, "--vdd-helper
    // enable <instance>")`, we must do the device-toggle and exit — NOT
    // spawn a second Tauri window. Same dispatch trick that
    // `run_session.exe` uses.
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(|s| s.as_str()) == Some("--vdd-helper") {
        return penflow_server::vdd::helper_main(&argv[1..]);
    }

    // One GUI per session, decided before anything with side effects: a
    // second launch must not rotate the running copy's log file or touch
    // the autostart entry. It shows the running copy's window and exits.
    // A launch that finds the guard taken waits a few seconds first: the
    // admin hand-off below starts the elevated copy and then exits, which
    // releases the guard to it.
    #[cfg(windows)]
    let instance: &'static single_instance::Guard = match single_instance::acquire(
        &single_instance::Names::for_app("Penflow"),
        std::time::Duration::from_secs(5),
    ) {
        single_instance::Outcome::First(g) => Box::leak(Box::new(g)),
        single_instance::Outcome::AlreadyRunning => return std::process::ExitCode::SUCCESS,
    };

    // Release builds have no console: send every eprintln! diagnostic
    // (engine, session, transport) to %APPDATA%\Penflow\logs\penflow.log,
    // keeping the previous 5 runs. Debug builds keep the console.
    #[cfg(not(debug_assertions))]
    if let Some(dir) = penflow_server::logfile::default_dir() {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let header = format!(
            "Penflow {} (pid {}, started at unix {started})",
            env!("CARGO_PKG_VERSION"),
            std::process::id()
        );
        let _ = penflow_server::logfile::redirect_stderr(&dir, 5, &header);
        eprintln!("[gui] {}", penflow_core::sysinfo::summary());
    }

    let initial_settings = settings::load();

    // Sync the autostart registry entry with the saved setting on every
    // launch so manual edits to the Run key don't drift out of band. Same
    // rule as save_settings: with run_as_admin the scheduled task does the
    // logon start, and a Run entry as well meant two launches per logon.
    let task_allowed = os::admin_task_allowed();
    if let Err(e) = os::set_autostart(wants_run_key(&initial_settings, task_allowed)) {
        eprintln!("[gui] autostart sync failed: {e}");
    }

    // Hand off to elevated copy if the user asked for admin and we
    // aren't already there. Skip for the elevated copy itself.
    //
    // Prefer the scheduled-task path: if a Penflow task with RL=HIGHEST
    // exists (created the first time the user toggled run_as_admin),
    // `schtasks /Run` launches an elevated copy WITHOUT a UAC prompt.
    // Fall back to ShellExecuteW(runas) — which DOES prompt — only
    // when no task is registered yet (e.g. fresh install where the
    // user enabled run_as_admin but the task creation hasn't happened
    // yet, or task got deleted out-of-band).
    if initial_settings.run_as_admin && !os::is_elevated() {
        let mut handed_off = false;
        if task_allowed && os::has_admin_task() {
            match os::run_admin_task() {
                Ok(()) => {
                    eprintln!("[gui] handed off via scheduled task (no UAC)");
                    handed_off = true;
                }
                Err(e) => {
                    eprintln!("[gui] schtasks /Run failed: {e}; falling back to UAC path");
                }
            }
        }
        if !handed_off {
            match os::relaunch_elevated() {
                Ok(()) => {
                    eprintln!("[gui] handed off to elevated copy via UAC");
                    handed_off = true;
                }
                Err(e) => {
                    eprintln!("[gui] elevated re-launch failed (continuing unelevated): {e}");
                }
            }
        }
        if handed_off {
            std::process::exit(0);
        }
    }

    // Running elevated with run_as_admin on: re-register the scheduled task
    // from the current definition (no UAC needed when elevated). Tasks
    // created by older versions kept Task Scheduler's defaults, which stop
    // Penflow on battery and after 72 hours; this updates them in place.
    //
    // Outside Program Files, remove a task instead: it would run an exe
    // any normal process can replace, i.e. elevation without a prompt.
    if os::is_elevated() {
        if uses_admin_task(&initial_settings, task_allowed) {
            if let Err(e) = os::create_admin_task(initial_settings.autostart) {
                eprintln!("[gui] refreshing the admin task failed: {e}");
            }
        } else if initial_settings.run_as_admin {
            if let Err(e) = os::delete_admin_task() {
                eprintln!("[gui] removing the admin task failed: {e}");
            }
        }
    }

    // Crash-recovery: if a previous Penflow instance died abnormally
    // (Task Manager kill, BSOD, panic before Drop ran) or the MSI
    // installer left VDD in its install-time enabled state, the device
    // is currently attached to the desktop without anything in user-
    // space holding it. The session-end disable never ran, the
    // persistent CONFIGFLAG_DISABLED was never written, and Windows
    // re-enumerated VDD enabled at boot — issue #22. Catch it here
    // before the GUI even renders, so the first session starts from a
    // clean off-state. Costs one UAC if leftover is real; silent
    // otherwise (no VDD installed, or already disabled).
    if let Ok(Some(mut ctrl)) = penflow_server::VddController::detect() {
        if vdd_currently_attached() {
            eprintln!(
                "[gui] startup: VDD attached without Penflow holding it; disabling for clean state"
            );
            match ctrl.disable() {
                Ok(()) => eprintln!("[gui] startup VDD disable OK"),
                Err(e) => {
                    eprintln!("[gui] startup VDD disable failed: {e} (continuing)");
                }
            }
        }
    }

    let initial_theme = initial_settings.theme;
    let settings: SharedSettings = Arc::new(RwLock::new(initial_settings));
    let service = Arc::new(Service::new(Arc::clone(&settings)));

    let app = tauri::Builder::default()
        .manage(AppState {
            settings: Arc::clone(&settings),
            service: Arc::clone(&service),
            system_is_dark: AtomicBool::new(true),
            active_theme: AtomicU8::new(theme_to_u8(initial_theme)),
            save_lock: tokio::sync::Mutex::new(()),
            os_sync_lock: tokio::sync::Mutex::new(()),
        })
        .setup({
            let service = Arc::clone(&service);
            let settings = Arc::clone(&settings);
            move |app| {
                // Record OS theme before overriding, apply saved theme,
                // keep the window alive on close (hide to tray), and track
                // OS theme flips when `theme` is set to `system`.
                if let Some(window) = app.get_webview_window("main") {
                    let state = app.state::<AppState>();
                    let os_dark = resolve_os_is_dark(&window);
                    state.system_is_dark.store(os_dark, Ordering::Relaxed);
                    apply_window_theme(&window, &state, initial_theme);

                    let w = window.clone();
                    let app_for_theme = app.handle().clone();
                    window.on_window_event(move |event| match event {
                        WindowEvent::CloseRequested { api, .. } => {
                            api.prevent_close();
                            let _ = w.hide();
                        }
                        WindowEvent::ThemeChanged(theme) => {
                            let st = app_for_theme.state::<AppState>();
                            if st.active_theme.load(Ordering::Relaxed)
                                == theme_to_u8(ThemePreference::System)
                            {
                                let is_dark = read_os_theme_is_dark()
                                    .unwrap_or(matches!(theme, tauri::Theme::Dark));
                                st.system_is_dark.store(is_dark, Ordering::Relaxed);
                                let _ = app_for_theme.emit("system-theme-changed", is_dark);
                            }
                        }
                        _ => {}
                    });
                }

                #[cfg(target_os = "windows")]
                spawn_accent_watcher(app.handle().clone());

                // System tray. Left-click toggles window visibility;
                // menu has explicit "Show" + "Quit". Quit exits the app
                // which fires RunEvent::ExitRequested → svc.stop().
                let chinese = settings
                    .read()
                    .expect("settings poisoned")
                    .language
                    .is_chinese();
                let (show_label, quit_label) = tray_labels(chinese);
                let tray_show = MenuItemBuilder::with_id("show", show_label).build(app)?;
                let tray_separator = PredefinedMenuItem::separator(app)?;
                let tray_quit = MenuItemBuilder::with_id("quit", quit_label).build(app)?;
                app.manage(TrayItems {
                    show: tray_show.clone(),
                    quit: tray_quit.clone(),
                });
                let tray_menu = MenuBuilder::new(app)
                    .items(&[&tray_show, &tray_separator, &tray_quit])
                    .build()?;

                let app_handle_menu = app.handle().clone();
                let app_handle_click = app.handle().clone();
                let _tray = TrayIconBuilder::with_id("penflow-tray")
                    .icon(app.default_window_icon().cloned().unwrap())
                    .tooltip("Penflow")
                    .menu(&tray_menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(move |_tray, event| match event.id().as_ref() {
                        "show" => show_main_window(&app_handle_menu),
                        "quit" => app_handle_menu.exit(0),
                        _ => {}
                    })
                    .on_tray_icon_event(move |_tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            if let Some(w) = app_handle_click.get_webview_window("main") {
                                if w.is_visible().unwrap_or(false) {
                                    let _ = w.hide();
                                } else {
                                    show_main_window(&app_handle_click);
                                }
                            }
                        }
                    })
                    .build(app)?;

                // Another launch asks us to come to the front.
                #[cfg(windows)]
                {
                    let handle = app.handle().clone();
                    single_instance::listen(instance, move || {
                        let h = handle.clone();
                        let _ = handle.run_on_main_thread(move || show_main_window(&h));
                    });
                }

                // Auto-start the service on launch.
                let svc = Arc::clone(&service);
                tauri::async_runtime::spawn(async move {
                    let _ = svc.start().await;
                });

                // Forward every state transition as a window event.
                let svc_for_pump = Arc::clone(&service);
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let mut rx = svc_for_pump.subscribe();
                    loop {
                        match rx.recv().await {
                            Ok(state) => {
                                let _ = app_handle.emit("service-state", state);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                                eprintln!("[gui] service-state receiver lagged by {n}; resyncing");
                                let _ = app_handle
                                    .emit("service-state", svc_for_pump.current_state().await);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });

                // Forward settings changes (e.g. Windows CCD / Win+P topology sync) to the UI.
                let svc_for_settings = Arc::clone(&service);
                let settings_for_pump = Arc::clone(&settings);
                let app_for_settings = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let mut rx = svc_for_settings.subscribe_settings();
                    loop {
                        match rx.recv().await {
                            Ok(updated) => {
                                let _ = app_for_settings.emit("settings-changed", updated);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                                eprintln!(
                                    "[gui] settings-changed receiver lagged by {n}; resyncing"
                                );
                                let snapshot =
                                    settings_for_pump.read().expect("settings poisoned").clone();
                                let _ = app_for_settings.emit("settings-changed", snapshot);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                Ok(())
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            set_topology,
            preview_pressure_curve,
            preview_tilt_sensitivity,
            get_status,
            start_service,
            stop_service,
            is_elevated,
            relaunch_as_admin,
            is_vdd_installed,
            install_vdd,
            list_monitors,
            list_gpu_adapters,
            is_vmulti_installed,
            vmulti_other_driver,
            install_vmulti,
            system_language_is_chinese,
            system_theme_is_dark,
            system_accent_color,
            set_window_theme,
            open_log_folder,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Penflow GUI");

    let cleanup_service = Arc::clone(&service);
    let cleanup_done = AtomicBool::new(false);
    app.run(move |_app_handle, event| match event {
        tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit => {
            // Stop the service synchronously once before exit so the
            // VddController inside the running session gets dropped on
            // a live tokio runtime — its Drop impl spawns the elevated
            // helper that disables the virtual display device. Skipping
            // this leaves the virtual monitor attached to the desktop
            // until the next `enable + disable` cycle.
            if !cleanup_done.swap(true, Ordering::AcqRel) {
                let svc = Arc::clone(&cleanup_service);
                tauri::async_runtime::block_on(async move {
                    let _ = svc.stop().await;
                });
            }
        }
        _ => {}
    });

    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod autostart_tests {
    use super::*;

    #[test]
    fn run_key_only_without_admin_task() {
        let mut s = Settings::default();
        for (autostart, admin, task_allowed, want) in [
            (false, false, true, false),
            (true, false, true, true),
            (false, true, true, false),
            (true, true, true, false),
            // Not under Program Files: no task, so autostart needs the Run
            // key (and the launch then elevates through UAC).
            (true, true, false, true),
            (false, true, false, false),
        ] {
            s.autostart = autostart;
            s.run_as_admin = admin;
            assert_eq!(
                wants_run_key(&s, task_allowed),
                want,
                "autostart={autostart} admin={admin} task_allowed={task_allowed}"
            );
        }
    }

    #[test]
    fn os_sync_plan_gates_each_side_effect_independently() {
        let base = Settings::default();

        // Unrelated edits (topology, touch, video, UI) trigger no OS calls.
        let mut unrelated = base.clone();
        unrelated.topology = crate::settings::TopologyMode::Duplicate;
        unrelated.disable_touch = true;
        unrelated.codec = crate::settings::SettingsCodec::H264;
        unrelated.bitrate_bps = 25_000_000;
        unrelated.theme = ThemePreference::Dark;
        assert_eq!(
            plan_os_sync(&base, &unrelated),
            OsSyncPlan {
                sync_startup: false,
                sync_vdd_xml: false,
            }
        );

        // Startup flags only.
        let mut startup_only = base.clone();
        startup_only.autostart = !base.autostart;
        assert_eq!(
            plan_os_sync(&base, &startup_only),
            OsSyncPlan {
                sync_startup: true,
                sync_vdd_xml: false,
            }
        );

        let mut admin_only = base.clone();
        admin_only.run_as_admin = !base.run_as_admin;
        assert_eq!(
            plan_os_sync(&base, &admin_only),
            OsSyncPlan {
                sync_startup: true,
                sync_vdd_xml: false,
            }
        );

        // GPU selection changes sync vdd_settings.xml.
        let mut gpu_only = base.clone();
        gpu_only.vdd_gpu = Some("Intel(R) UHD Graphics".into());
        assert_eq!(
            plan_os_sync(&base, &gpu_only),
            OsSyncPlan {
                sync_startup: false,
                sync_vdd_xml: true,
            }
        );

        // VDD resolution or FPS changes sync vdd_settings.xml.
        let mut vdd_only = base.clone();
        vdd_only.vdd_resolution.width = 1920;
        vdd_only.vdd_resolution.height = 1080;
        assert_eq!(
            plan_os_sync(&base, &vdd_only),
            OsSyncPlan {
                sync_startup: false,
                sync_vdd_xml: true,
            }
        );

        let mut fps_only = base.clone();
        fps_only.fps = if base.fps == 60 { 90 } else { 60 };
        assert_eq!(
            plan_os_sync(&base, &fps_only),
            OsSyncPlan {
                sync_startup: false,
                sync_vdd_xml: true,
            }
        );

        // Both together.
        let mut both = vdd_only.clone();
        both.run_as_admin = !base.run_as_admin;
        assert_eq!(
            plan_os_sync(&base, &both),
            OsSyncPlan {
                sync_startup: true,
                sync_vdd_xml: true,
            }
        );
    }

    #[test]
    fn merge_webview_settings_preserves_authoritative_topology() {
        let cur = Settings {
            topology: crate::settings::TopologyMode::Duplicate,
            bitrate_bps: 20_000_000,
            ..Settings::default()
        };

        let incoming = Settings {
            topology: crate::settings::TopologyMode::Extend,
            bitrate_bps: 35_000_000,
            disable_touch: true,
            ..Settings::default()
        };

        let merged = merge_webview_settings(&cur, &incoming);
        assert_eq!(merged.topology, crate::settings::TopologyMode::Duplicate);
        assert_eq!(merged.bitrate_bps, 35_000_000);
        assert!(merged.disable_touch);
    }

    use crate::settings::DuplicateResolution;
    #[test]
    fn needs_idle_restart_tracks_session_scoped_fields() {
        let base = Settings::default();
        assert!(!needs_idle_restart(&base, &base));

        // Live-updated, OS-only, and UI-only fields must not restart the service.
        let mut live_or_ui = base.clone();
        live_or_ui.topology = crate::settings::TopologyMode::Duplicate;
        live_or_ui.disable_touch = true;
        live_or_ui.autostart = true;
        live_or_ui.run_as_admin = true;
        live_or_ui.language = crate::settings::Language::Zh;
        live_or_ui.theme = ThemePreference::Dark;
        live_or_ui.tilt_sensitivity = 1.5;
        live_or_ui.pressure_curve.x1 = 0.4;
        live_or_ui.bindings.button_0 = crate::settings::Binding::Barrel;
        live_or_ui.macros = vec![crate::settings::MacroDefinition {
            id: "m1".into(),
            name: "Undo".into(),
            steps: Vec::new(),
        }];
        assert!(!needs_idle_restart(&base, &live_or_ui));

        // Each session-scoped field triggers an idle restart.
        type Mutator = fn(&mut Settings);
        let cases: [(&str, Mutator); 10] = [
            ("vdd_resolution.width", |s| s.vdd_resolution.width = 1920),
            ("vdd_resolution.height", |s| s.vdd_resolution.height = 1080),
            ("duplicate_resolution -> Native", |s| {
                s.duplicate_resolution = DuplicateResolution::Native;
            }),
            ("duplicate_resolution -> Fixed", |s| {
                s.duplicate_resolution = DuplicateResolution::Fixed {
                    width: 1920,
                    height: 1200,
                };
            }),
            ("vdd_gpu", |s| {
                s.vdd_gpu = Some("Intel(R) UHD Graphics".into())
            }),
            ("target_monitor", |s| {
                s.target_monitor = Some(r"\\.\DISPLAY2".into())
            }),
            ("bitrate_bps", |s| s.bitrate_bps = 50_000_000),
            ("fps", |s| s.fps = 60),
            ("codec", |s| s.codec = crate::settings::SettingsCodec::H264),
            ("hud_enabled", |s| s.hud_enabled = !s.hud_enabled),
        ];
        for (name, mutate) in cases {
            let mut next = base.clone();
            mutate(&mut next);
            assert!(
                needs_idle_restart(&base, &next),
                "{name} change should require an idle restart"
            );
        }

        // Changes to width or height within Fixed also trigger a restart.
        let fixed_base = Settings {
            duplicate_resolution: DuplicateResolution::Fixed {
                width: 1920,
                height: 1200,
            },
            ..base
        };
        let mut fixed_w = fixed_base.clone();
        fixed_w.duplicate_resolution = DuplicateResolution::Fixed {
            width: 1280,
            height: 1200,
        };
        assert!(needs_idle_restart(&fixed_base, &fixed_w));

        let mut fixed_h = fixed_base.clone();
        fixed_h.duplicate_resolution = DuplicateResolution::Fixed {
            width: 1920,
            height: 800,
        };
        assert!(needs_idle_restart(&fixed_base, &fixed_h));
    }
}

#[cfg(test)]
mod accent_tests {
    use super::*;

    #[test]
    fn dwm_accent_decoders_handle_abgr_and_argb() {
        // Windows default blue #0078d4: ABGR = 0xffd47800, ARGB = 0xc40078d4.
        assert_eq!(accent_abgr_to_hex(0xffd4_7800), "#0078d4");
        assert_eq!(colorization_argb_to_hex(0xc400_78d4), "#0078d4");
    }
}
