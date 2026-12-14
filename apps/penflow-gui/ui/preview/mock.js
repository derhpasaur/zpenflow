// Fake Tauri backend for preview.html. Answers the commands App.jsx uses
// from URL parameters; see preview.html.

const q = new URLSearchParams(location.search);
const STATES = {
    connected: { state: "connected", device_width: 2880, device_height: 1800, peer: "adb:5LL21V5000084", pen: "VMulti" },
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
    bitrate_bps: 50_000_000,
    fps: 60,
    codec: "hevc",
    bindings: {
        button_0: { kind: "shortcut", keys: ["Ctrl"], mode: "hold" },
        button_1: { kind: "shortcut", keys: ["Shift"], mode: "hold" },
        button_2: { kind: "shortcut", keys: ["E"], mode: "tap" },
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
    topology: q.get("mode") ?? "extend",
    screen_off: false,
    disable_touch: false,
    language: q.get("lang") ?? "zh",
};

const listeners = new Map();
let nextId = 1;

function emit(event, payload) {
    for (const [, l] of listeners) if (l.event === event) window[`_${l.handler}`]?.({ event, payload });
}

const handlers = {
    get_settings: () => settings,
    save_settings: ({ new: next }) => { settings = next; },
    preview_pressure_curve: ({ curve }) => { settings = { ...settings, pressure_curve: curve }; },
    preview_tilt_sensitivity: ({ tiltSensitivity, tilt_sensitivity }) => { const v = tiltSensitivity ?? tilt_sensitivity; settings = { ...settings, tilt_sensitivity: v }; },
    get_status: () => status,
    start_service: () => { status = STATES.listening; emit("service-state", status); },
    stop_service: () => { status = STATES.stopped; emit("service-state", status); },
    is_elevated: () => q.get("elevated") === "1",
    relaunch_as_admin: () => {},
    is_vdd_installed: () => q.get("vdd") !== "0",
    is_vmulti_installed: () => q.get("pen") !== "0",
    install_vdd: () => new Promise((r) => setTimeout(r, 800)),
    install_vmulti: () => new Promise((r) => setTimeout(r, 800)),
    system_language_is_chinese: () => true,
    open_log_folder: () => {},
    "plugin:event|listen": ({ event, handler }) => {
        const id = nextId++;
        listeners.set(id, { event, handler });
        return id;
    },
    "plugin:event|unlisten": ({ eventId }) => { listeners.delete(eventId); },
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
    const index = { home: 0, display: 1, pen: 2, system: 3 }[page] ?? 0;
    const tryOpen = () => {
        const buttons = document.querySelectorAll("nav button");
        if (buttons.length > index) buttons[index].click();
        else setTimeout(tryOpen, 50);
    };
    setTimeout(tryOpen, 50);
}
