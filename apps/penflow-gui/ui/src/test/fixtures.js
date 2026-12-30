import { DEFAULT_PRESSURE_CURVE } from "../lib/pressureCurve.js";

export function makeSettings(overrides = {}) {
    return {
        topology: "extend",
        target_monitor: null,
        vdd_resolution: { width: 2880, height: 1800 },
        duplicate_resolution: { mode: "match_extend" },
        fps: 60,
        codec: "hevc",
        bitrate_bps: 20_000_000,
        disable_touch: false,
        autostart: false,
        run_as_admin: false,
        hud_enabled: true,
        language: "en",
        theme: "system",
        pressure_curve: { ...DEFAULT_PRESSURE_CURVE },
        tilt_sensitivity: 1.0,
        macros: [],
        bindings: {
            button_0: { kind: "eraser" },
            button_1: { kind: "barrel" },
            button_2: { kind: "mouse", button: "right", mode: "tap" },
        },
        ...overrides,
    };
}

export function makeMonitors() {
    return [
        { device_name: "\\\\.\\DISPLAY1", width: 2560, height: 1440, is_primary: true },
        { device_name: "\\\\.\\DISPLAY2", width: 1920, height: 1080, is_primary: false },
    ];
}

export function createDeferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
        resolve = res;
        reject = rej;
    });
    return { promise, resolve, reject };
}