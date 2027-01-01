import { describe, it, expect } from "vitest";
import {
    DEFAULT_RESOLUTION,
    MAX_MACRO_STEPS,
    phase,
    topologyLabel,
    bpsToMbps,
    snapToStep,
    parseSpinNumber,
    numericSpinValue,
    clampEven,
    evenSpinValue,
    findGpuByName,
    formatGpuChoice,
    resolveSelectedGpuLabel,
    rebaseSessionSigForTopology,
    resolutionKey,
    normalizeDuplicateResolution,
    duplicateResolutionKey,
    duplicateResolutionSummary,
    stripDevicePrefix,
    findMonitorByDevice,
    resolveSelectedMonitorLabel,
    resolveMonitorShortName,
    eventToPenflowKey,
    splitKeySpecToKeys,
    normalizeMacroStep,
    serializeMacroStep,
    normalizeMacroDef,
    cloneMacroDef,
    macrosEqual,
    macroListsEqual,
    bindingToState,
    stateToBinding,
    sessionParamsSignature,
    computeAutoSaveKey,
} from "./helpers.js";
import { translator } from "./i18n.js";

const t = translator("en");

describe("phase", () => {
    it("maps listening and disconnected to waiting", () => {
        expect(phase({ state: "listening" })).toBe("waiting");
        expect(phase({ state: "disconnected" })).toBe("waiting");
    });

    it("preserves known phases and falls back to preparing", () => {
        expect(phase({ state: "connected" })).toBe("connected");
        expect(phase({ state: "connecting" })).toBe("connecting");
        expect(phase({ state: "stopped" })).toBe("stopped");
        expect(phase({ state: "error" })).toBe("error");
        expect(phase({ state: "unexpected" })).toBe("preparing");
    });
});

describe("display, video & numeric helpers", () => {
    it("resolves topology labels", () => {
        expect(topologyLabel("extend", t)).toBe(t("extend"));
        expect(topologyLabel("duplicate", t)).toBe(t("duplicate"));
        expect(topologyLabel("pen_only", t)).toBe(t("penOnly"));
        expect(topologyLabel(undefined, t)).toBe(t("extend"));
    });

    it("converts bps to rounded Mbps", () => {
        expect(bpsToMbps(50_000_000)).toBe(50);
        expect(bpsToMbps(12_600_000)).toBe(13);
    });

    it("clamps and snaps values to step", () => {
        expect(snapToStep(10, 24, 165, 1)).toBe(24);
        expect(snapToStep(200, 24, 165, 1)).toBe(165);
        expect(snapToStep(123.6, 24, 165, 1)).toBe(124);
        expect(snapToStep(13, 5, 100, 5)).toBe(15);
        expect(snapToStep("not-a-number", 5, 100, 5)).toBe(5);
    });

    it("parses spin button values and clamps even dimensions", () => {
        expect(parseSpinNumber({ value: 42 })).toBe(42);
        expect(parseSpinNumber({ displayValue: " 120.4 " })).toBe(120.4);
        expect(parseSpinNumber({ displayValue: "   " })).toBeNull();
        expect(parseSpinNumber({ displayValue: "abc" })).toBeNull();
        expect(numericSpinValue({ displayValue: "120.6" })).toBe(121);

        expect(clampEven(1921, 640, 7680)).toBe(1922);
        expect(clampEven(639, 640, 7680)).toBe(640);
        expect(clampEven(7681, 640, 7680)).toBe(7680);
        expect(evenSpinValue({ displayValue: "1081" }, 480, 4320)).toBe(1082);
    });

    it("normalizes and summarizes resolutions", () => {
        expect(resolutionKey({ width: 2880, height: 1800 })).toBe("2880x1800");
        expect(resolutionKey({ width: 1234, height: 568 })).toBe("custom");

        expect(normalizeDuplicateResolution(null)).toEqual({ mode: "match_extend" });
        expect(normalizeDuplicateResolution({ mode: "native" })).toEqual({ mode: "native" });
        expect(normalizeDuplicateResolution({ width: 1920, height: 1080 })).toEqual({
            mode: "fixed",
            width: 1920,
            height: 1080,
        });

        expect(duplicateResolutionKey({ mode: "match_extend" })).toBe("auto_match_extend");
        expect(duplicateResolutionKey({ mode: "native" })).toBe("auto_native");
        expect(duplicateResolutionKey({ mode: "fixed", width: 1920, height: 1080 })).toBe("1920x1080");
        expect(duplicateResolutionKey({ mode: "fixed", width: 1400, height: 900 })).toBe("custom");

        expect(
            duplicateResolutionSummary({ mode: "match_extend" }, DEFAULT_RESOLUTION, { state: "stopped" }, t),
        ).toBe("2880×1800");
        expect(
            duplicateResolutionSummary(
                { mode: "native" },
                DEFAULT_RESOLUTION,
                { state: "connected", device_width: 2200, device_height: 1440 },
                t,
            ),
        ).toBe("2200×1440");
        expect(
            duplicateResolutionSummary({ mode: "native" }, DEFAULT_RESOLUTION, { state: "waiting" }, t),
        ).toBe(t("dupResNativeShort"));
    });

    it("matches and formats monitors", () => {
        const monitors = [
            { device_name: "\\\\.\\DISPLAY1", width: 2560, height: 1440, is_primary: true },
            { device_name: "\\\\.\\DISPLAY2", width: 1920, height: 1080, is_primary: false },
        ];

        expect(stripDevicePrefix("\\\\.\\DISPLAY1")).toBe("DISPLAY1");
        expect(findMonitorByDevice("  \\\\.\\display2 ", monitors)).toEqual(monitors[1]);
        expect(resolveSelectedMonitorLabel(null, monitors, t)).toBe(t("primaryMonitorAuto"));
        expect(resolveSelectedMonitorLabel("\\\\.\\DISPLAY1", monitors, t)).toContain("DISPLAY1 · 2560×1440");
        expect(resolveSelectedMonitorLabel("\\\\.\\DISPLAY9", monitors, t)).toBe(
            t("monitorDisconnected", { name: "DISPLAY9" }),
        );
        expect(resolveMonitorShortName(null, monitors, t)).toBe(t("primaryMonitor"));
        expect(resolveMonitorShortName("\\\\.\\DISPLAY2", monitors, t)).toBe("DISPLAY2");
    });

    it("matches and formats GPU adapters", () => {
        const gpus = [
            { name: "Intel(R) UHD Graphics", kind: "integrated" },
            { name: "NVIDIA GeForce RTX 4060 Laptop GPU", kind: "discrete" },
            { name: "Custom Display Adapter", kind: "unknown" },
        ];

        expect(findGpuByName("intel(r) uhd graphics", gpus)).toEqual(gpus[0]);
        expect(findGpuByName("default", gpus)).toBeNull();
        expect(formatGpuChoice(gpus[0], t)).toBe(`Intel(R) UHD Graphics (${t("gpuIntegratedTag")})`);
        expect(formatGpuChoice(gpus[1], t)).toBe(
            `NVIDIA GeForce RTX 4060 Laptop GPU (${t("gpuDiscreteTag")})`,
        );
        expect(formatGpuChoice(gpus[2], t)).toBe("Custom Display Adapter");

        expect(resolveSelectedGpuLabel(null, gpus, t)).toBe(t("vddGpuAuto"));
        expect(resolveSelectedGpuLabel("default", gpus, t)).toBe(t("vddGpuAuto"));
        expect(resolveSelectedGpuLabel("Intel(R) UHD Graphics", gpus, t)).toBe(
            `Intel(R) UHD Graphics (${t("gpuIntegratedTag")})`,
        );
        expect(resolveSelectedGpuLabel("AMD Radeon RX 7900 XTX", gpus, t)).toBe(
            t("gpuDisconnected", { name: "AMD Radeon RX 7900 XTX" }),
        );
    });
});

describe("keyboard & shortcut helpers", () => {
    it("maps KeyboardEvent codes and keys to Penflow tokens", () => {
        expect(eventToPenflowKey({ code: "ControlLeft", key: "Control" })).toBe("LCtrl");
        expect(eventToPenflowKey({ code: "KeyZ", key: "z" })).toBe("Z");
        expect(eventToPenflowKey({ code: "Digit7", key: "7" })).toBe("7");
        expect(eventToPenflowKey({ code: "F12", key: "F12" })).toBe("F12");
        expect(eventToPenflowKey({ code: "Numpad3", key: "3" })).toBe("Numpad3");
        expect(eventToPenflowKey({ code: "ArrowUp", key: "ArrowUp" })).toBe("Up");
        expect(eventToPenflowKey({ code: "", key: "a" })).toBe("A");
        expect(eventToPenflowKey({ code: "", key: "Shift" })).toBe("LShift");
        expect(eventToPenflowKey({ code: "Unidentified", key: "Dead" })).toBe("");
    });

    it("splits key specs with canonical modifier ordering and deduplication", () => {
        expect(splitKeySpecToKeys("Shift + LCtrl + Shift + Z")).toEqual(["LCtrl", "Shift", "Z"]);
        expect(splitKeySpecToKeys("")).toEqual([]);
    });
});

describe("macro & binding helpers", () => {
    it("normalizes and serializes macro steps cleanly", () => {
        const legacy = normalizeMacroStep({ op: "key_tap", key: "Shift+LCtrl+Z" });
        expect(legacy._uid).toMatch(/^step_/);
        expect(legacy.kind).toBe("key_tap");
        expect(legacy.keys).toEqual(["LCtrl", "Shift", "Z"]);
        expect(serializeMacroStep(legacy)).toEqual({ kind: "key_tap", keys: ["LCtrl", "Shift", "Z"] });

        expect(normalizeMacroStep({ kind: "delay_ms", ms: 99999 }).ms).toBe(5000);
        expect(normalizeMacroStep({ kind: "delay_ms", ms: -10 }).ms).toBe(0);
        expect(normalizeMacroStep({ kind: "delay_ms", ms: "bad" }).ms).toBe(50);
        expect(serializeMacroStep({ kind: "delay_ms", ms: "bad" })).toEqual({ kind: "delay_ms", ms: 0 });
    });

    it("caps macro steps, deep-clones, and compares equality ignoring _uid", () => {
        const oversized = {
            id: "m1",
            name: "Big",
            steps: Array.from({ length: MAX_MACRO_STEPS + 10 }, () => ({ kind: "delay_ms", ms: 10 })),
        };
        const norm = normalizeMacroDef(oversized);
        expect(norm.steps).toHaveLength(MAX_MACRO_STEPS);

        const a = normalizeMacroDef({
            id: "m2",
            name: "Undo",
            steps: [{ _uid: "step_a", kind: "key_tap", keys: ["LCtrl", "Z"] }],
        });
        const b = cloneMacroDef(a);
        b.steps[0]._uid = "step_b";
        expect(macrosEqual(a, b)).toBe(true);
        expect(macroListsEqual([a], [b])).toBe(true);

        b.steps[0].keys.push("Shift");
        expect(a.steps[0].keys).toEqual(["LCtrl", "Z"]);
        expect(macrosEqual(a, b)).toBe(false);
    });

    it("round-trips bindings and migrates legacy binding variants", () => {
        expect(bindingToState({ kind: "key_tap", key: "LCtrl+Z" })).toEqual({
            kind: "shortcut",
            keys: ["LCtrl", "Z"],
            mode: "tap",
            mouse: "left",
            macroId: "",
        });
        expect(bindingToState({ kind: "key_hold", key: "Space" }).mode).toBe("hold");
        expect(bindingToState({ kind: "key_chord", keys: ["LCtrl", "K"] })).toMatchObject({
            kind: "shortcut",
            keys: ["LCtrl", "K"],
            mode: "tap",
        });
        expect(bindingToState({ kind: "mouse_button", button: "middle" })).toMatchObject({
            kind: "mouse",
            mouse: "middle",
            mode: "hold",
        });

        expect(stateToBinding({ kind: "shortcut", keys: ["LCtrl", "", "E"], mode: "tap" })).toEqual({
            kind: "shortcut",
            keys: ["LCtrl", "E"],
            mode: "tap",
        });
        expect(stateToBinding({ kind: "mouse", mouse: "x1", mode: "hold" })).toEqual({
            kind: "mouse",
            button: "x1",
            mode: "hold",
        });
        expect(stateToBinding({ kind: "macro", macroId: "m1" })).toEqual({ kind: "macro", macro_id: "m1" });
        expect(stateToBinding({ kind: "macro", macroId: "" })).toEqual({ kind: "macro" });
    });
});

describe("sessionParamsSignature & computeAutoSaveKey", () => {
    const base = {
        topology: "extend",
        vdd_resolution: { width: 2880, height: 1800 },
        duplicate_resolution: { mode: "match_extend" },
        target_monitor: null,
        fps: 120,
        codec: "hevc",
        bitrate_bps: 50_000_000,
        hud_enabled: true,
        macros: [
            { id: "m1", name: "Undo", steps: [{ _uid: "step_1", kind: "key_tap", keys: ["LCtrl", "Z"] }] },
        ],
    };

    it("tracks session parameters while ignoring non-session fields", () => {
        expect(sessionParamsSignature(base)).toBe(
            sessionParamsSignature({ ...base, topology: "duplicate", macros: [] }),
        );
        expect(sessionParamsSignature(base)).not.toBe(sessionParamsSignature({ ...base, fps: 60 }));
    });

    it("ignores topology and step _uid in computeAutoSaveKey", () => {
        const slots = [{ kind: "eraser", keys: [], mode: "hold", mouse: "left", macroId: "" }];
        const same = {
            ...base,
            topology: "pen_only",
            macros: [
                {
                    id: "m1",
                    name: "Undo",
                    steps: [{ _uid: "step_999", kind: "key_tap", keys: ["LCtrl", "Z"] }],
                },
            ],
        };
        expect(computeAutoSaveKey(base, slots)).toBe(computeAutoSaveKey(same, slots));
        expect(computeAutoSaveKey(base, slots)).not.toBe(computeAutoSaveKey({ ...base, fps: 90 }, slots));
    });

    it("scopes vdd_gpu in sessionParamsSignature to extend mode and rebases on topology switch", () => {
        const extAuto = { ...base, topology: "extend", vdd_gpu: null };
        const extIntel = { ...base, topology: "extend", vdd_gpu: "Intel(R) UHD Graphics" };
        const dupAuto = { ...base, topology: "duplicate", vdd_gpu: null };
        const dupIntel = { ...base, topology: "duplicate", vdd_gpu: "Intel(R) UHD Graphics" };

        expect(sessionParamsSignature(extAuto)).not.toBe(sessionParamsSignature(extIntel));
        expect(sessionParamsSignature(dupAuto)).toBe(sessionParamsSignature(dupIntel));

        const rebased = rebaseSessionSigForTopology(
            sessionParamsSignature(extIntel),
            "duplicate",
            "Intel(R) UHD Graphics",
        );
        expect(rebased).toBe(sessionParamsSignature(dupIntel));

        // Preserves non-GPU edits across topology rebasing.
        const fpsEdited = { ...extIntel, fps: 60 };
        expect(
            rebaseSessionSigForTopology(
                sessionParamsSignature(extIntel),
                "duplicate",
                "Intel(R) UHD Graphics",
            ),
        ).not.toBe(sessionParamsSignature({ ...fpsEdited, topology: "duplicate" }));
    });
});
