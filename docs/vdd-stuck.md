# VDD on-demand lifecycle: resolution, hardening, and postmortems

## Current Architecture & Resolution

The original failure ("driver reports healthy, no monitor in DXGI") was a
Windows display-topology gap, not a missing PnP enable call. Enabling the VDD
devnode starts the UMDF/IddCx driver and publishes a Monitor-class child
(`Generic Monitor (VDD by MTT)`), but Windows often leaves that newly available
target detached from the desktop until CCD activates it. While it is
available-but-inactive, `IDXGIAdapter::EnumOutputs` only lists physical
displays.

The current production lifecycle in `crates/penflow-server/src/vdd.rs` and
`crates/penflow-server/src/session.rs` handles the full connect -> capture ->
disconnect cycle as follows:

1. **Deferred `vdd_settings.xml` write (`vdd_prepare_settings`):** After
   `HELLO_ANDROID` arrives, `Session::bring_up_vdd` trims the requested VDD
   height proportionally to the tablet's `top_inset_px` (aligned down to mod-8)
   and invokes `vdd_prepare_settings` right before enabling the VDD so the
   driver's EDID publishes the exact session resolution.
2. **Disable-before-Enable cycle (`ensure_disabled_before_enable`):** Before
   enabling, Penflow checks `CM_Get_DevNode_Status` (`devnode_is_disabled`). If
   the device is already enabled or faulted (leftover from a crash, manual
   enable, or stale resolution), Penflow runs `devcon disable` ->
   `verify_devnode_disabled` -> `settle_after_disable` before `devcon enable`.
   Because `devcon enable` is a no-op on an already-started devnode, this cycle
   guarantees `mttvdd.dll` restarts and re-reads the updated `vdd_settings.xml`.
3. **Persistent PnP toggle via bundled `devcon.exe` + resident elevated helper:**
   `CM_Enable_DevNode` / `CM_Disable_DevNode` only flipped runtime state, so
   root-enumerated VDD nodes silently re-enabled after reboot (issue #22).
   Penflow now uses the bundled `vdd/devcon.exe` (`@<instance_id>`), which
   persists `CONFIGFLAG_DISABLED` in the registry. When running unelevated,
   `VddController::enable` spawns a single elevated resident helper
   (`--vdd-helper resident <instance_id> <event_base> <parent_pid>`) that
   performs Disable-before-Enable (if needed) + `devcon enable`, signals
   `<event_base>-done`, and then waits on `<event_base>-stop` **or** parent
   process exit (orphan recovery on crash/kill) before running `devcon disable`.
   This keeps unelevated operation to one UAC prompt per session and logs traces
   to `%TEMP%\penflow-vdd-helper.log`.
4. **Explicit CCD path activation via `QueryDisplayConfig(QDC_ALL_PATHS)`:**
   During `wait_for_virtual_monitor`, `activate_available_display_paths`
   queries `QDC_ALL_PATHS`, preserves all currently active paths verbatim, and
   activates inactive `targetAvailable` VDD paths on unused VidPn sources via
   `SetDisplayConfig(SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | SDC_SAVE_TO_DATABASE | ...)`
   (with Windows 10/11 flag-set fallback). Relying only on
   `SDC_TOPOLOGY_EXTEND` could fail when Windows' saved topology database kept
   the virtual display detached; `SDC_TOPOLOGY_EXTEND` remains as a fallback
   after 1 s if no inactive available target has appeared yet.
5. **DisplayConfig source-to-target matching + baseline-diff fallback:**
   MTT VDD appears in DXGI as a generic `\\.\DISPLAYxx` on the physical GPU
   adapter (e.g. `\\.\DISPLAY28 on NVIDIA GeForce RTX 5070`), so
   `MonitorInfo::looks_virtual` is `false`. `wait_for_virtual_monitor` now
   resolves active CCD targets matching `looks_like_vdd_target` (`Virtual
   Display Driver`, `MttVDD`, `MTT1337`, `IddSample`, `VDD`) to their GDI
   device name via `DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME`
   (`active_vdd_gdi_device_names`) and matches that DXGI output directly
   (`pick_virtual_monitor`), falling back to `looks_virtual` and then a
   non-VDD baseline diff (`snapshot_attached_monitor_keys` strips active VDD
   outputs so a reused `\\.\DISPLAYxx` across Disable-before-Enable cannot
   poison the baseline).
6. **Saved-topology mode override (`force_monitor_mode`):**
   If Windows replays a stale saved resolution via `SDC_VIRTUAL_MODE_AWARE`,
   `Session::bring_up_vdd` calls `ChangeDisplaySettingsExW` with
   `CDS_UPDATEREGISTRY` to apply the target `(width, height, fps)` and persist
   it to the saved topology database, then re-polls DXGI until the new
   dimensions take effect (up to 3 s).
7. **Post-disable detach settling (`settle_after_disable`):**
   After `devcon disable` and `verify_devnode_disabled`, `VddController::disable`
   polls both DXGI (`has_unsettled_virtual_monitor`) and CCD
   (`has_active_vdd_display_path`) for up to 4 s plus a 200 ms post-detach
   buffer so DWM and WUDFHost finish releasing composition resources before a
   quick reconnect or topology switch.

### Do not use `RELOAD_DRIVER` on the VDD named pipe

Do not use the VDD pipe's `RELOAD_DRIVER` command (`\\.\pipe\MTTVirtualDisplayPipe`)
as recovery. After Penflow sent `RELOAD_DRIVER` on VDD 25.7.23, Windows logged
`WUDFUnhandledException` events for `mttvdd.dll` (`0xc0000005`), followed by
UMDF offline events (the 25.7.23 pipe reload handler treats a named-pipe handle
as a WDF object context before calling `InitAdapter()`). Always apply
`vdd_settings.xml` changes via Disable-before-Enable (`devcon disable` ->
`devcon enable`).

---

## Follow-up: `MF_E_UNSUPPORTED_D3D_TYPE` only on the VDD output

After VDD enable + DisplayConfig activation started landing a real DXGI output,
the engine still failed on the first encoded frame from that output:

```
submit_frame failed: 0xC00D6D76 (MF_E_UNSUPPORTED_D3D_TYPE)
wait_for_keyframe: timed out, 0 packets popped
```

The same engine, same encoder, and same NVIDIA HEVC MFT worked when capturing
the physical `\\.\DISPLAY1`. Switching the VDD resolution, settling longer
after `SetDisplayConfig`, and zero-clearing the keepalive texture all changed
nothing.

### Root cause: two `ID3D11Device` objects, cross-device `CopyResource`

The engine was building **two** D3D11 devices on the same adapter:

- `ctx` — used by `ColorConverter` (BGRA->NV12 VideoProcessor) and `MfBackend`
  (the MFT's `ID3D11Device` via `MFCreateDXGIDeviceManager`).
- `capturer_ctx` — a fresh `D3d11Context::create_on_adapter(...)` for the DDA
  capturer, on the same adapter LUID but a distinct `ID3D11Device`.

The pipeline's per-frame hot path then did:

```rust
ctx.immediate_context.CopyResource(&keepalive, &dda_frame.texture);
//                                  ^^^^^^^^^   ^^^^^^^^^^^^^^^^^^
//                                  on `ctx`    on `capturer_ctx`
```

`ID3D11DeviceContext::CopyResource` is only defined when source and destination
belong to the **same** `ID3D11Device`. Cross-device copies are undefined
behavior. NVIDIA's user-mode driver happened to fast-path physical DDA copies
between two devices sharing a KMT context, whereas on the freshly attached VDD
output that fast path did not fire and the NVIDIA HEVC MFT rejected the surface
in `ProcessInput` with `0xC00D6D76` (`MF_E_UNSUPPORTED_D3D_TYPE` /
`MF_E_DXGI_NEW_VIDEO_DEVICE`).

### Fix

Share **one** `ID3D11Device` across capturer, converter, and encoder:

- `crates/penflow-core/src/d3d11.rs`: `impl Clone for D3d11Context` (COM
  `AddRef`, sharing the same underlying device and immediate context).
- `crates/penflow-core/src/lib.rs` (`EngineBuilder::start`): pass `ctx.clone()`
  for `capturer_ctx` instead of creating a second device on the adapter.
- `crates/penflow-server/src/session.rs`: keep the 500 ms post-attach sleep
  strictly as a modest DXGI re-enumeration settle buffer.
- `crates/penflow-core/src/pipeline.rs`: `describe_texture` helper under
  `PENFLOW_PIPELINE_TRACE` for dumping width/height/format/bind/usage per stage.
- `crates/penflow-core/examples/encoder_texture_probe.rs`: standalone
  BGRA -> NV12 -> MF HEVC probe (`cargo run -p penflow-core --example
  encoder_texture_probe -- 2880 1800`) to isolate encoder vs. capture/VDD
  failures.

### Lesson

DDA hands back a texture owned by the `ID3D11Device` passed to
`IDXGIOutput1::DuplicateOutput`. Every downstream consumer (`CopyResource`,
`VideoProcessor`, MFT `ProcessInput`, shader views) must use that **same
device** (adapter LUID equality is not sufficient). If two devices are ever
required, use an explicit shared-resource handoff (`KEYED_MUTEX` /
`D3D11_RESOURCE_MISC_SHARED_NTHANDLE`).

---

## Original Investigation Record

### Goal & Test Rig

- **Goal:** Programmatically enable
  [VirtualDrivers/Virtual-Display-Driver](https://github.com/VirtualDrivers/Virtual-Display-Driver)
  (25.7+) only while an Android client is connected, capture the virtual
  display, and disable it cleanly on disconnect so the idle desktop has no
  extra monitor.
- **Setup:** Windows 11 Pro 26200, NVIDIA RTX 5070 (driver 555+), VDD at
  `ROOT\DISPLAY\0001` (`Virtual Display Driver`), alongside other display IDDs
  (MuMu Player, Wacom MovinkPad InstantPenDisplay) excluded by
  `matches_vdd_heuristic`.

### Original Failure Mode (Pre-Fix)

- PnP enable succeeded (`status=0x0180200b`, `problem=0x00000000`:
  `DN_STARTED | DN_DRIVER_LOADED | DN_ROOT_ENUMERATED`, no `DN_HAS_PROBLEM`),
  persisting cleanly for 15 s.
- Without CCD path activation, polling `IDXGIFactory6` every 150 ms for 15 s
  only showed the physical output (`\\.\DISPLAY1 on NVIDIA GeForce RTX 5070`).
- Verification probe command:
  `cargo run -p penflow-server --example run_session -- --vdd-probe`
  confirmed that after enable + DisplayConfig activation, DXGI enumerates the
  new output (e.g. `\\.\DISPLAY28 on NVIDIA GeForce RTX 5070`) and cleanup
  disable removes it cleanly.

### External Diagnostic Signals

Outside the driver there is no direct API to check whether
`IddCxMonitorArrival` fired for a given DEVINST. Practical external signals:

- DXGI outputs (`IDXGIFactory::EnumAdapters1` + `IDXGIAdapter::EnumOutputs`)
- `QueryDisplayConfig(QDC_ALL_PATHS)` / `QDC_ONLY_ACTIVE_PATHS` +
  `DisplayConfigGetDeviceInfo` (target + source names)
- Monitor-class PnP children and `CM_Get_DevNode_Status`
- `%TEMP%\penflow-vdd-helper.log` (elevated helper trace)
- Windows `Application` / `System` / `Microsoft-Windows-Kernel-Pnp/Configuration`
  event logs and `C:\VirtualDisplayDriver\Logs` (when driver logging is enabled)
