import { DEFAULT_PRESSURE_CURVE } from "../lib/pressureCurve.js";

export function makeSettings(overrides = {}) {
    return {
        topology: "extend",
        target_monitor: null,
        vdd_gpu: null,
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

export function makeGpuAdapters() {
    return [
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
    ];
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
