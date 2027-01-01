// Fake Tauri backend for preview.html. Answers the commands App.jsx uses
// from URL parameters; see preview.html.

const q = new URLSearchParams(location.search);
const STATES = {
    connected: {
        state: "connected",
        device_width: 2880,
        device_height: 1800,
        peer: "adb:5LL21V5000084",
        pen: "VMulti",
    },
    listening: { state: "listening" },
    connecting: { state: "connecting", peer: "adb:5LL21V5000084" },
    preparing: { state: "preparing" },
    stopped: { state: "stopped" },
    error: {
        state: "error",
        message:
            "session: could not start video [2880x1800@60 HEVC on \\\\.\\DISPLAY29]: IMFActivate::ActivateObject (encoder MFT) failed (HRESULT 0x8000FFFF)",
    },
};

let status = STATES[q.get("state") ?? "connected"] ?? STATES.connected;
let settings = {
    vdd_resolution: { width: 2880, height: 1800 },
    bitrate_bps: 25_000_000,
    fps: 60,
    codec: "hevc",
    bindings: {
        button_0: { kind: "eraser" },
        button_1: { kind: "barrel" },
        button_2: { kind: "mouse", button: "right", mode: "tap" },
    },
    macros: [],
    pressure_curve: {
        x1: 0.25,
        y1: 0.25,
        x2: 0.75,
        y2: 0.75,
        input_min: 0.0,
        input_max: 1.0,
        output_min: 0.0,
        output_max: 1.0,
    },
    tilt_sensitivity: 1.0,
    autostart: true,
    run_as_admin: false,
    hud_enabled: true,
    vdd_gpu: null,
    topology: q.get("mode") ?? "extend",
    duplicate_resolution: { mode: "match_extend" },
    target_monitor: null,
    disable_touch: false,
    language: q.get("lang") ?? "en",
};

const listeners = new Map();
let nextId = 1;

function emit(event, payload) {
    for (const [, l] of listeners) if (l.event === event) window[`_${l.handler}`]?.({ event, payload });
}

const handlers = {
    get_settings: () => settings,
    save_settings: ({ new: next }) => {
        // Mirror Rust Phase 2 hardening: topology is mutated via set_topology / Win+P only.
        settings = { ...next, topology: settings.topology };
    },
    set_topology: ({ mode }) => {
        settings = { ...settings, topology: mode };
    },
    list_monitors: () => [
        { device_name: "\\\\.\\DISPLAY1", width: 3840, height: 2400, is_primary: true },
        { device_name: "\\\\.\\DISPLAY2", width: 2560, height: 1440, is_primary: false },
    ],
    list_gpu_adapters: () => [
        {
            name: "Intel(R) UHD Graphics",
            vendor_id: 0x8086,
            device_id: 0x46a6,
            dedicated_vram_bytes: 128 * 1024 * 1024,
            kind: "integrated",
        },
        {
            name: "NVIDIA GeForce RTX 4060 Laptop GPU",
            vendor_id: 0x10de,
            device_id: 0x28e0,
            dedicated_vram_bytes: 8 * 1024 * 1024 * 1024,
            kind: "discrete",
        },
    ],
    preview_pressure_curve: ({ curve }) => {
        settings = { ...settings, pressure_curve: curve };
    },
    preview_tilt_sensitivity: ({ tiltSensitivity, tilt_sensitivity }) => {
        const v = tiltSensitivity ?? tilt_sensitivity;
        settings = { ...settings, tilt_sensitivity: v };
    },
    get_status: () => status,
    start_service: () => {
        status = STATES.listening;
        emit("service-state", status);
    },
    stop_service: () => {
        status = STATES.stopped;
        emit("service-state", status);
    },
    is_elevated: () => q.get("elevated") === "1",
    relaunch_as_admin: () => {},
    is_vdd_installed: () => q.get("vdd") !== "0",
    is_vmulti_installed: () => q.get("pen") !== "0",
    vmulti_other_driver: () => null,
    install_vdd: () => new Promise((r) => setTimeout(r, 800)),
    install_vmulti: () => new Promise((r) => setTimeout(r, 800)),
    system_language_is_chinese: () => true,
    set_window_theme: () => {},
    open_log_folder: () => {},
    "plugin:event|listen": ({ event, handler }) => {
        const id = nextId++;
        listeners.set(id, { event, handler });
        return id;
    },
    "plugin:event|unlisten": ({ eventId }) => {
        listeners.delete(eventId);
    },
};

// DevTools helper to simulate external Win+P / Windows Display Settings sync.
window.__emitWinP = (mode) => {
    settings = { ...settings, topology: mode };
    emit("settings-changed", settings);
};

window.__TAURI_INTERNALS__ = {
    invoke: async (cmd, args) => {
        const h = handlers[cmd];
        if (!h) throw new Error(`preview mock: no handler for ${cmd}`);
        return h(args ?? {});
    },
    transformCallback: (cb) => {
        const id = nextId++;
        window[`_${id}`] = cb;
        return id;
    },
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
};
window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };

// ?page= opens a page by clicking its nav button once the UI is up.
const page = q.get("page");
if (page) {
    const index = { home: 0, display: 1, pen: 2, macros: 3, system: 4 }[page] ?? 0;
    const tryOpen = () => {
        const buttons = document.querySelectorAll("nav button");
        if (buttons.length > index) buttons[index].click();
        else setTimeout(tryOpen, 50);
    };
    setTimeout(tryOpen, 50);
}
