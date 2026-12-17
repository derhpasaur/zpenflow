<div align="center">

# Penflow

**Turn your Wacom MovinkPad into a real Windows pen display — full pressure, tilt, and Windows Ink — over a USB cable.**

[![CI](https://github.com/derhpasaur/zpenflow/actions/workflows/ci.yml/badge.svg)](https://github.com/derhpasaur/zpenflow/actions/workflows/ci.yml)
[![Release](https://github.com/derhpasaur/zpenflow/actions/workflows/release.yml/badge.svg)](https://github.com/derhpasaur/zpenflow/actions/workflows/release.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%2B-0078d4.svg)](#platform-support)

This is a fork of [**zhangyushao0/zpenflow**](https://github.com/zhangyushao0/zpenflow).

</div>

---

## Changes from Upstream

This fork builds on [upstream `zpenflow`](https://github.com/zhangyushao0/zpenflow) with the following additions:

- **Expanded Pro Pen 3 button bindings:**
  - **App pen profiles** — Set bindings and curve profiles on a per-application basis.
  - **Shortcuts** — inline key picker supporting side-specific modifiers (`LCtrl`/`RCtrl`, `LShift`/`RShift`, `LAlt`/`RAlt`, `LWin`/`RWin`), Numpad keys, and Context Menu (`Menu`) with tap/hold functionality.
  - **Tap/Hold Mouse buttons** — adds Back/Forward (`X1` / `X2`) alongside Left, Right, and Middle.
  - **Macro support** — Create and save macros, up to 64 steps with delays, executed on a host background worker.
  - **Hold-to-erase & Barrel switch** — New barrel switch and updated erase button behaviour to match native Surface / Wacom Feel / Windows Ink implementation.
  - Binding changes apply mid-session without reconnecting.
- **Interactive pressure curve & tilt sensitivity:**
  - Graph editor to tune pressure curve (including deadzone/saturation and output min/max), switch between presets (*Linear*, *Soft*, *Firm*, *Custom*), and adjust tilt sensitivity.
- **Distraction-free Android client & Device Owner Kiosk Mode:**
  - Keeps the tablet screen awake and suppresses floating heads-up notifications via Do Not Disturb access while drawing.
  - Optional **Device Owner Kiosk Mode** (`LOCK_TASK_FEATURE_NONE`) locks system bars and edge gestures, managed via a triple-press **Volume Down** menu (*Enter / Unlock Kiosk Mode*, *Auto-lock on open*, *Exit App*, and in-app *Remove Device Owner…* without a factory reset).
  - Supports local keystore signing in Gradle so debug builds can update a Device-Owner-provisioned tablet in place (`adb install -r`).
- **Virtual Display Driver (VDD) & GPU updates:**
  - Hardened VDD startup with Disable-before-Enable settings reload, `QueryDisplayConfig` source-to-target output matching, and mode-settle polling so custom resolutions apply reliably.

## Quick install (Windows)

1. Download the latest **Penflow_*.msi** from the [Releases page](https://github.com/derhpasaur/zpenflow/releases).
2. Run it. The installer registers Penflow under Programs and installs the Virtual Display Driver and the VMulti pen driver in one go (single UAC prompt). If Penflow later says *Pen driver not installed*, click **Install**: without it the pen falls back to Windows' synthetic pointer, and drawing apps such as Krita miss strokes.
3. On your Movink Pad Pro 14:
   - Enable **Developer options** → **USB debugging**.
   - Install the [Penflow Android client](https://github.com/derhpasaur/zpenflow/releases) APK (also attached to each release).
   - *(Optional)* Grant **Settings → Apps → Special app access → Do Not Disturb access → Penflow** so floating notifications stay hidden while drawing.
4. Connect the tablet via USB. Approve the *Allow USB debugging from this computer* prompt on the tablet.
5. Launch **Penflow** from the Start Menu. The status badge flips to *connected* once the Android app handshakes.

### Optional: Android Kiosk Mode (Device Owner)

To prevent accidental notification-shade pull-downs or bottom edge-gesture exits while drawing, Penflow supports Android **Device Owner Kiosk Mode**:

1. Temporarily remove all accounts on the tablet under **Settings → Passwords & accounts** (and any secondary users/work profiles).
2. Connect the tablet over USB and provision Penflow once:
   ```powershell
   adb shell dpm set-device-owner dev.penflow/.PenflowAdminReceiver
   ```
3. Add your accounts back under **Settings → Passwords & accounts**.
4. Inside Penflow, **triple-press Volume Down** to open the **Penflow (Device Owner)** menu:
   - **Enter / Unlock Kiosk Mode** — locks system bars and edge exits (`LOCK_TASK_FEATURE_NONE`).
   - **Auto-lock on open** — automatically enters Kiosk Mode whenever Penflow launches.
   - **Exit App** — unlocks and closes Penflow.
   - **Remove Device Owner…** — revokes Device Owner status cleanly so Penflow can be uninstalled normally without a factory reset.

*(In-place APK updates via `adb install -r` preserve Device Owner provisioning as long as the APK is signed with the same release keystore. To verify full Lock Task Mode while locked, run `adb shell dumpsys activity activities | Select-String "mLockTaskModeState"` and confirm `mLockTaskModeState=1`.)*

## Build from source

### Prerequisites

- Windows 10 22H2+ or Windows 11 (x64)
- [Rust stable](https://rustup.rs) ≥ 1.76
- [Node.js](https://nodejs.org) 20.x
- Tauri CLI: `cargo install tauri-cli --version "^2.0" --locked`
- WebView2 Runtime (preinstalled on Win11; auto-installed by the MSI on Win10)
- JDK 17 + Android SDK / Android Studio Hedgehog+ (only for the Android client)

### Build everything

```powershell
git clone https://github.com/derhpasaur/zpenflow.git
cd zpenflow

# One-time: download MttVDD, adb, and VMulti driver binaries.
# The MSI bundle references these files; they're not committed.
powershell -ExecutionPolicy Bypass -File installer/fetch-vdd.ps1
powershell -ExecutionPolicy Bypass -File installer/fetch-adb.ps1
powershell -ExecutionPolicy Bypass -File installer/fetch-vmulti.ps1

# Front-end deps & bundle (re-run `npm run build` after UI edits)
cd apps/penflow-gui/ui
npm install
npm run build
cd ../../..

# Workspace check
cargo build --workspace
cargo test --workspace

# Build the MSI
cd apps/penflow-gui/src-tauri
cargo tauri build --bundles msi
cd ../../..
# → target/release/bundle/msi/Penflow_<version>_x64_en-US.msi

# Build the APK
cd android
./gradlew testDebugUnitTest assembleDev
# → app/build/outputs/apk/dev/app-dev.apk
```

### Run the GUI in dev mode (no MSI)

```powershell
cd apps/penflow-gui/src-tauri
cargo tauri dev
```

For Android builds and local keystore signing (so debug APKs can update a Device-Owner-provisioned tablet in place), see [`CONTRIBUTING.md`](CONTRIBUTING.md#android-app).

## Architecture overview

```
zpenflow/
├── crates/
│   ├── penflow-protocol/        wire-format constants + types
│   ├── penflow-transport/       Transport trait + ADB impl
│   ├── penflow-core/            DXGI capture, MF/NVENC encode, Win32/VMulti pen inject
│   ├── penflow-server/          tokio session orchestrator + VDD lifecycle
│   └── penflow-sim/             fake tablet, scenarios, trace replay
├── apps/
│   ├── penflow-gui/             Tauri 2 + React + Fluent UI desktop app
│   └── penflow-media/           GPU-pinned media worker exe
├── android/                     Android client (Kotlin)
├── installer/                   WiX MSI fragment + VDD/ADB/VMulti fetchers
└── docs/                        design + research notes
```

See [`ARCHITECTURE.md`](ARCHITECTURE.md) for how the pieces fit, and [`docs/redesign-0.3.md`](docs/redesign-0.3.md) for the full architectural rationale.

## Documentation

- [`ARCHITECTURE.md`](ARCHITECTURE.md) — workspace + crate map, public traits, input & kiosk architecture.
- [`docs/redesign-0.3.md`](docs/redesign-0.3.md) — the 0.3 design: media routes, media worker, session reliability, latency, input.
- [`docs/history/`](docs/history/) — the original design and bring-up notes.
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — dev setup, Android signing, lint / test commands, branching.

## Prior art & influences

This project is a fork of [**zpenflow**](https://github.com/zhangyushao0/zpenflow). All credit goes to zhangyushao0 and all upstream contributors for their work.

## Contributing

PRs welcome. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) first — short version: `cargo fmt && cargo clippy -- -D warnings && cargo test` must all pass, and follow the design doc unless your change argues a case to update it.

## License

Dual-licensed under [**MIT**](LICENSE-MIT) or [**Apache-2.0**](LICENSE-APACHE) at your option.

The bundled `MttVDD` driver is © its respective authors under MPL-2.0; `devcon.exe` is © Microsoft, redistributed under the WDK redist terms. *Wacom*, *Movink*, and *Pro Pen 3* are trademarks of Wacom Co., Ltd. Penflow is not affiliated with or endorsed by Wacom.