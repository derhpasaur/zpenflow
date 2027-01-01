// ---------- status & phase ----------

export const PHASE_COLOR = {
    connected: "var(--pf-phase-connected)",
    waiting: "var(--pf-phase-waiting)",
    connecting: "var(--pf-phase-waiting)",
    preparing: "var(--pf-phase-idle)",
    stopped: "var(--pf-phase-idle)",
    error: "var(--pf-phase-error)",
};

/** "waiting" covers listening and disconnected: both wait for the tablet. */
export function phase(state) {
    switch (state.state) {
        case "connected":
        case "connecting":
        case "preparing":
        case "stopped":
        case "error":
            return state.state;
        case "listening":
        case "disconnected":
            return "waiting";
        default:
            return "preparing";
    }
}

// ---------- display, video & monitors ----------

export const DEFAULT_RESOLUTION = { width: 2880, height: 1800 };
export const MIN_VDD_WIDTH = 640;
export const MIN_VDD_HEIGHT = 480;
export const MAX_VDD_WIDTH = 7680;
export const MAX_VDD_HEIGHT = 4320;

export const DEFAULT_DUPLICATE_RESOLUTION = { mode: "match_extend" };
export const PRIMARY_MONITOR_SENTINEL = "__primary__";

export const RESOLUTION_GROUPS = [
    {
        key: "16:10",
        labelKey: "resGroup16x10",
        presets: [
            { key: "2880x1800", width: 2880, height: 1800, native: true },
            { key: "2560x1600", width: 2560, height: 1600 },
            { key: "1920x1200", width: 1920, height: 1200 },
        ],
    },
    {
        key: "1.53:1",
        labelKey: "resGroupMvp11",
        presets: [
            { key: "2200x1440", width: 2200, height: 1440, native: true },
            { key: "1920x1256", width: 1920, height: 1256 },
            { key: "1760x1152", width: 1760, height: 1152 },
        ],
    },
    {
        key: "16:9",
        labelKey: "resGroup16x9",
        presets: [
            { key: "2560x1440", width: 2560, height: 1440 },
            { key: "1920x1080", width: 1920, height: 1080 },
            { key: "1600x900", width: 1600, height: 900 },
        ],
    },
];
export const RESOLUTION_PRESETS = RESOLUTION_GROUPS.flatMap((g) => g.presets);

export const MIN_FPS = 24;
export const MAX_FPS = 165;
export const FPS_PRESETS = [24, 30, 48, 60, 90, 120, 144, 165];

export const MIN_BITRATE_MBPS = 5;
export const MAX_BITRATE_MBPS = 100;
export const BITRATE_PRESETS = Array.from({ length: 20 }, (_, i) => (i + 1) * 5);

export function topologyOptions(t) {
    return [
        { value: "extend", label: t("extend") },
        { value: "duplicate", label: t("duplicate") },
        { value: "pen_only", label: t("penOnly") },
    ];
}

export function topologyLabel(topology, t) {
    if (topology === "duplicate") return t("duplicate");
    if (topology === "pen_only") return t("penOnly");
    return t("extend");
}

export function bpsToMbps(bps) {
    return Math.round(bps / 1_000_000);
}

export function snapToStep(value, min, max, step = 1) {
    const n = Number(value);
    if (!Number.isFinite(n)) return min;
    const clamped = Math.min(max, Math.max(min, n));
    if (step <= 1) return Math.round(clamped);
    const snapped = min + Math.round((clamped - min) / step) * step;
    return Math.min(max, Math.max(min, snapped));
}

export function parseSpinNumber(data) {
    const raw = data.value ?? data.displayValue;
    if (raw === null || raw === undefined) return null;
    if (typeof raw === "string" && raw.trim() === "") return null;
    const value = typeof raw === "number" ? raw : Number(raw);
    return Number.isFinite(value) ? value : null;
}

export function numericSpinValue(data) {
    const value = parseSpinNumber(data);
    return value === null ? null : Math.round(value);
}

export function clampEven(value, min, max) {
    const even = Math.ceil(value / 2) * 2;
    return Math.max(min, Math.min(max, even));
}

export function evenSpinValue(data, min, max) {
    const value = parseSpinNumber(data);
    return value === null ? null : clampEven(value, min, max);
}

export function presetLabel(p, t) {
    return `${p.width}×${p.height}${p.native ? ` (${t("native")})` : ""}`;
}

export function resolutionKey(r, presets = RESOLUTION_PRESETS) {
    const key = `${r.width}x${r.height}`;
    return presets.some((p) => p.key === key) ? key : "custom";
}

export function normalizeDuplicateResolution(raw) {
    if (!raw || typeof raw !== "object") return DEFAULT_DUPLICATE_RESOLUTION;
    if (raw.mode === "match_extend" || raw.mode === "native") return { mode: raw.mode };
    if (raw.mode === "fixed" || (typeof raw.width === "number" && typeof raw.height === "number")) {
        return {
            mode: "fixed",
            width: raw.width ?? DEFAULT_RESOLUTION.width,
            height: raw.height ?? DEFAULT_RESOLUTION.height,
        };
    }
    return DEFAULT_DUPLICATE_RESOLUTION;
}

export function duplicateResolutionKey(dup) {
    if (dup.mode === "match_extend") return "auto_match_extend";
    if (dup.mode === "native") return "auto_native";
    return resolutionKey(dup);
}

export function duplicateResolutionSummary(dup, vddRes, status, t) {
    if (dup.mode === "match_extend") return `${vddRes.width}×${vddRes.height}`;
    if (dup.mode === "native") {
        if (status?.state === "connected" && status.device_width && status.device_height) {
            return `${status.device_width}×${status.device_height}`;
        }
        return t("dupResNativeShort");
    }
    return `${dup.width}×${dup.height}`;
}

export function stripDevicePrefix(deviceName) {
    return String(deviceName ?? "").replace(/^\\\\\.\\/, "");
}

export function findMonitorByDevice(targetMonitor, monitors) {
    if (!targetMonitor) return null;
    const needle = targetMonitor.trim().toLowerCase();
    return monitors.find((m) => m.device_name.trim().toLowerCase() === needle) ?? null;
}

export function formatMonitorChoice(m, t) {
    const name = stripDevicePrefix(m.device_name);
    const primary = m.is_primary ? ` (${t("monitorPrimaryTag")})` : "";
    return `${name} · ${m.width}×${m.height}${primary}`;
}

export function resolveSelectedMonitorLabel(targetMonitor, monitors, t) {
    if (!targetMonitor) return t("primaryMonitorAuto");
    const matched = findMonitorByDevice(targetMonitor, monitors);
    if (matched) return formatMonitorChoice(matched, t);
    return t("monitorDisconnected", { name: stripDevicePrefix(targetMonitor) });
}

export function resolveMonitorShortName(targetMonitor, monitors, t) {
    if (!targetMonitor) return t("primaryMonitor");
    const matched = findMonitorByDevice(targetMonitor, monitors);
    return stripDevicePrefix(matched ? matched.device_name : targetMonitor);
}

export const AUTO_GPU_SENTINEL = "__auto__";

export function normalizeGpuName(targetGpu) {
    if (typeof targetGpu !== "string") return null;
    const trimmed = targetGpu.trim();
    if (!trimmed || trimmed.toLowerCase() === "default") return null;
    return targetGpu;
}

export function findGpuByName(targetGpu, gpus) {
    const normalized = normalizeGpuName(targetGpu);
    if (!normalized || !Array.isArray(gpus)) return null;
    const needle = normalized.trim().toLowerCase();
    return (
        gpus.find((g) => g.name === normalized) ??
        gpus.find((g) => g.name.trim().toLowerCase() === needle) ??
        null
    );
}

export function formatGpuChoice(gpu, t) {
    if (!gpu) return "";
    if (gpu.kind === "integrated") return `${gpu.name} (${t("gpuIntegratedTag")})`;
    if (gpu.kind === "discrete") return `${gpu.name} (${t("gpuDiscreteTag")})`;
    return gpu.name;
}

export function resolveSelectedGpuLabel(targetGpu, gpus, t) {
    const normalized = normalizeGpuName(targetGpu);
    if (!normalized) return t("vddGpuAuto");
    const matched = findGpuByName(normalized, gpus);
    if (matched) return formatGpuChoice(matched, t);
    return t("gpuDisconnected", { name: normalized });
}

// ---------- keyboard & shortcuts ----------

export const MODIFIER_ITEMS = [
    { token: "LCtrl", label: "LCtrl", desc: "Left Control" },
    { token: "RCtrl", label: "RCtrl", desc: "Right Control" },
    { token: "LShift", label: "LShift", desc: "Left Shift" },
    { token: "RShift", label: "RShift", desc: "Right Shift" },
    { token: "LAlt", label: "LAlt", desc: "Left Alt" },
    { token: "RAlt", label: "RAlt", desc: "Right Alt" },
    { token: "LWin", label: "LWin", desc: "Left Windows" },
    { token: "RWin", label: "RWin", desc: "Right Windows" },
];

export const MODIFIER_TOKENS = MODIFIER_ITEMS.map((m) => m.token);

export const MOD_ORDER = [
    "LCtrl",
    "RCtrl",
    "Ctrl",
    "LShift",
    "RShift",
    "Shift",
    "LAlt",
    "RAlt",
    "Alt",
    "LWin",
    "RWin",
    "Win",
];

export const LEGACY_MOD_TO_LEFT = {
    Ctrl: "LCtrl",
    Shift: "LShift",
    Alt: "LAlt",
    Win: "LWin",
};

export const KEY_GROUPS = [
    {
        id: "letters",
        labelKey: "keyCatLetters",
        items: Array.from({ length: 26 }, (_, i) => {
            const ch = String.fromCharCode(65 + i);
            return { token: ch, label: ch, search: `${ch} key${ch}` };
        }),
    },
    {
        id: "numbers",
        labelKey: "keyCatNumbers",
        items: Array.from({ length: 10 }, (_, i) => {
            const d = String(i);
            return { token: d, label: d, search: `${d} digit${d}` };
        }),
    },
    {
        id: "function",
        labelKey: "keyCatFunction",
        items: Array.from({ length: 24 }, (_, i) => {
            const f = `F${i + 1}`;
            return { token: f, label: f, search: f };
        }),
    },
    {
        id: "navEdit",
        labelKey: "keyCatNavEdit",
        items: [
            { token: "Space", label: "Space", desc: "Spacebar", search: "space spacebar" },
            { token: "Enter", label: "Enter", desc: "Return", search: "enter return" },
            { token: "Tab", label: "Tab", search: "tab" },
            { token: "Backspace", label: "Backspace", search: "backspace back" },
            { token: "Escape", label: "Escape", desc: "Esc", search: "escape esc" },
            { token: "Delete", label: "Delete", desc: "Del", search: "delete del" },
            { token: "Insert", label: "Insert", desc: "Ins", search: "insert ins" },
            { token: "Home", label: "Home", search: "home" },
            { token: "End", label: "End", search: "end" },
            { token: "PageUp", label: "PageUp", desc: "PgUp", search: "pageup pgup prior" },
            { token: "PageDown", label: "PageDown", desc: "PgDn", search: "pagedown pgdn next" },
            { token: "Up", label: "Up", desc: "Arrow Up", search: "up arrowup" },
            { token: "Down", label: "Down", desc: "Arrow Down", search: "down arrowdown" },
            { token: "Left", label: "Left", desc: "Arrow Left", search: "left arrowleft" },
            { token: "Right", label: "Right", desc: "Arrow Right", search: "right arrowright" },
        ],
    },
    {
        id: "punctuation",
        labelKey: "keyCatPunctuation",
        items: [
            { token: "[", label: "[", desc: "Left Bracket", search: "[ bracketleft open bracket" },
            { token: "]", label: "]", desc: "Right Bracket", search: "] bracketright close bracket" },
            { token: "-", label: "-", desc: "Minus / Hyphen", search: "- minus hyphen dash" },
            { token: "=", label: "=", desc: "Equal / Plus", search: "= equal plus" },
            { token: ",", label: ",", desc: "Comma", search: ", comma" },
            { token: ".", label: ".", desc: "Period / Dot", search: ". period dot" },
            { token: "/", label: "/", desc: "Slash", search: "/ slash forward" },
            { token: ";", label: ";", desc: "Semicolon", search: "; semicolon" },
            { token: "'", label: "'", desc: "Quote", search: "' quote apostrophe" },
            { token: "\\", label: "\\", desc: "Backslash", search: "\\ backslash" },
            { token: "`", label: "`", desc: "Backquote / Tilde", search: "` backquote grave tilde" },
        ],
    },
    {
        id: "numpad",
        labelKey: "keyCatNumpad",
        items: [
            ...Array.from({ length: 10 }, (_, i) => ({
                token: `Numpad${i}`,
                label: `Numpad${i}`,
                desc: `Num ${i}`,
                search: `numpad${i} num ${i}`,
            })),
            { token: "NumpadAdd", label: "NumpadAdd", desc: "Num +", search: "numpadadd num + plus add" },
            {
                token: "NumpadSubtract",
                label: "NumpadSubtract",
                desc: "Num -",
                search: "numpadsubtract num - minus",
            },
            {
                token: "NumpadMultiply",
                label: "NumpadMultiply",
                desc: "Num *",
                search: "numpadmultiply num * multiply",
            },
            {
                token: "NumpadDivide",
                label: "NumpadDivide",
                desc: "Num /",
                search: "numpaddivide num / divide",
            },
            {
                token: "NumpadDecimal",
                label: "NumpadDecimal",
                desc: "Num .",
                search: "numpaddecimal num . decimal",
            },
        ],
    },
    {
        id: "system",
        labelKey: "keyCatSystem",
        items: [
            { token: "CapsLock", label: "CapsLock", desc: "Caps", search: "capslock caps" },
            { token: "NumLock", label: "NumLock", search: "numlock" },
            { token: "ScrollLock", label: "ScrollLock", search: "scrolllock scroll" },
            {
                token: "PrintScreen",
                label: "PrintScreen",
                desc: "PrtSc",
                search: "printscreen prtsc snapshot",
            },
            { token: "Pause", label: "Pause", desc: "Break", search: "pause break" },
        ],
    },
];

const KEY_CODE_MAP = {
    ControlLeft: "LCtrl",
    ControlRight: "RCtrl",
    ShiftLeft: "LShift",
    ShiftRight: "RShift",
    AltLeft: "LAlt",
    AltRight: "RAlt",
    MetaLeft: "LWin",
    MetaRight: "RWin",
    Space: "Space",
    Enter: "Enter",
    NumpadEnter: "Enter",
    Tab: "Tab",
    Backspace: "Backspace",
    Escape: "Escape",
    Delete: "Delete",
    Insert: "Insert",
    Home: "Home",
    End: "End",
    PageUp: "PageUp",
    PageDown: "PageDown",
    ArrowUp: "Up",
    ArrowDown: "Down",
    ArrowLeft: "Left",
    ArrowRight: "Right",
    BracketLeft: "[",
    BracketRight: "]",
    Minus: "-",
    Equal: "=",
    Comma: ",",
    Period: ".",
    Slash: "/",
    Semicolon: ";",
    Quote: "'",
    Backslash: "\\",
    Backquote: "`",
    NumpadAdd: "NumpadAdd",
    NumpadSubtract: "NumpadSubtract",
    NumpadMultiply: "NumpadMultiply",
    NumpadDivide: "NumpadDivide",
    NumpadDecimal: "NumpadDecimal",
    CapsLock: "CapsLock",
    NumLock: "NumLock",
    ScrollLock: "ScrollLock",
    PrintScreen: "PrintScreen",
    Pause: "Pause",
};

export function eventToPenflowKey(e) {
    const code = e.code || "";
    if (KEY_CODE_MAP[code]) return KEY_CODE_MAP[code];
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    if (/^Numpad[0-9]$/.test(code)) return code;
    const key = e.key || "";
    if (/^[a-zA-Z]$/.test(key)) return key.toUpperCase();
    if (/^[0-9]$/.test(key)) return key;
    if (key === "Control") return "LCtrl";
    if (key === "Shift") return "LShift";
    if (key === "Alt") return "LAlt";
    if (key === "Meta") return "LWin";
    return "";
}

export function splitKeySpecToKeys(spec) {
    const parts = (spec || "")
        .split("+")
        .map((x) => x.trim())
        .filter(Boolean);
    const mods = [];
    const rest = [];
    for (const p of parts) {
        if (MOD_ORDER.includes(p)) {
            if (!mods.includes(p)) mods.push(p);
        } else {
            rest.push(p);
        }
    }
    const orderedMods = MOD_ORDER.filter((m) => mods.includes(m));
    return [...orderedMods, ...rest];
}

// ---------- pen, macros & bindings ----------

export const BUTTON_SLOTS = [
    { id: "button_0", labelKey: "button1" },
    { id: "button_1", labelKey: "button2" },
    { id: "button_2", labelKey: "button3" },
];

export const DEFAULT_SLOTS = [
    { kind: "eraser", keys: [], mode: "hold", mouse: "left", macroId: "" },
    { kind: "barrel", keys: [], mode: "hold", mouse: "left", macroId: "" },
    { kind: "mouse", keys: [], mode: "tap", mouse: "right", macroId: "" },
];

export const MAX_MACRO_STEPS = 64;

export function mouseButtonOptions(t) {
    return [
        ["left", t("mouseLeft")],
        ["middle", t("mouseMiddle")],
        ["right", t("mouseRight")],
        ["x1", t("mouseX1")],
        ["x2", t("mouseX2")],
    ];
}

let nextStepUid = 1;
export function createStepUid() {
    return `step_${nextStepUid++}`;
}

export function normalizeMacroStep(step) {
    const _uid = typeof step?._uid === "string" && step._uid ? step._uid : createStepUid();
    if (!step || typeof step !== "object") return { _uid, kind: "key_tap", keys: [] };
    const kind = step.kind ?? step.op;
    switch (kind) {
        case "key_tap":
        case "key_down":
        case "key_up": {
            const keys =
                Array.isArray(step.keys) && step.keys.length > 0
                    ? step.keys.filter(Boolean)
                    : typeof step.key === "string" && step.key
                      ? splitKeySpecToKeys(step.key)
                      : [];
            return { _uid, kind, keys };
        }
        case "mouse_tap":
        case "mouse_down":
        case "mouse_up":
            return { _uid, kind, button: step.button ?? "left" };
        case "delay_ms": {
            const ms = Number(step.ms);
            return {
                _uid,
                kind: "delay_ms",
                ms: Number.isFinite(ms) ? Math.max(0, Math.min(5000, Math.round(ms))) : 50,
            };
        }
        default:
            return { _uid, kind: "key_tap", keys: [] };
    }
}

export function serializeMacroStep(step) {
    const kind = step.kind ?? step.op;
    switch (kind) {
        case "key_tap":
        case "key_down":
        case "key_up":
            return {
                kind,
                keys: Array.isArray(step.keys) ? step.keys.filter(Boolean) : [],
            };
        case "mouse_tap":
        case "mouse_down":
        case "mouse_up":
            return { kind, button: step.button ?? "left" };
        case "delay_ms": {
            const ms = Number(step.ms);
            return {
                kind: "delay_ms",
                ms: Number.isFinite(ms) ? Math.max(0, Math.min(5000, Math.round(ms))) : 0,
            };
        }
        default:
            return { kind: "delay_ms", ms: 0 };
    }
}

export function createMacroId() {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
        return `macro_${crypto.randomUUID().slice(0, 8)}`;
    }
    return `macro_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

export function normalizeMacroDef(m) {
    if (!m || typeof m !== "object") {
        return { id: createMacroId(), name: "", steps: [] };
    }
    return {
        id: typeof m.id === "string" && m.id.trim() ? m.id.trim() : createMacroId(),
        name: typeof m.name === "string" ? m.name : "",
        steps: Array.isArray(m.steps) ? m.steps.slice(0, MAX_MACRO_STEPS).map(normalizeMacroStep) : [],
    };
}

export function serializeMacroDef(m) {
    return {
        id: m.id,
        name: m.name ?? "",
        steps: Array.isArray(m.steps) ? m.steps.slice(0, MAX_MACRO_STEPS).map(serializeMacroStep) : [],
    };
}

export function cloneMacroDef(m) {
    const norm = normalizeMacroDef(m);
    return {
        id: norm.id,
        name: norm.name,
        steps: norm.steps.map((st) => ({ ...st, ...(st.keys ? { keys: [...st.keys] } : {}) })),
    };
}

export function macrosEqual(a, b) {
    if (!a && !b) return true;
    if (!a || !b) return false;
    return JSON.stringify(serializeMacroDef(a)) === JSON.stringify(serializeMacroDef(b));
}

export function macroListsEqual(a, b) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
        if (!macrosEqual(a[i], b[i])) return false;
    }
    return true;
}

/** A Rust `Binding` value as editor state (normalizing legacy variants). */
export function bindingToState(binding) {
    const s = { kind: "none", keys: [], mode: "hold", mouse: "left", macroId: "" };
    if (!binding || typeof binding !== "object") return s;
    switch (binding.kind) {
        case "shortcut":
            s.kind = "shortcut";
            s.keys = Array.isArray(binding.keys) ? binding.keys.filter(Boolean) : [];
            s.mode = binding.mode === "tap" ? "tap" : "hold";
            break;
        case "key_tap":
            s.kind = "shortcut";
            s.keys = splitKeySpecToKeys(binding.key ?? "");
            s.mode = "tap";
            break;
        case "key_hold":
            s.kind = "shortcut";
            s.keys = splitKeySpecToKeys(binding.key ?? "");
            s.mode = "hold";
            break;
        case "key_chord":
            s.kind = "shortcut";
            s.keys = Array.isArray(binding.keys) ? binding.keys.filter(Boolean) : [];
            s.mode = "tap";
            break;
        case "mouse":
            s.kind = "mouse";
            s.mouse = binding.button ?? "left";
            s.mode = binding.mode === "tap" ? "tap" : "hold";
            break;
        case "mouse_button":
            s.kind = "mouse";
            s.mouse = binding.button ?? "left";
            s.mode = "hold";
            break;
        case "macro":
            s.kind = "macro";
            s.macroId = typeof binding.macro_id === "string" ? binding.macro_id : "";
            break;
        case "barrel":
        case "eraser":
        case "none":
            s.kind = binding.kind;
            break;
    }
    return s;
}

export function stateToBinding(s) {
    switch (s.kind) {
        case "none":
            return { kind: "none" };
        case "barrel":
            return { kind: "barrel" };
        case "eraser":
            return { kind: "eraser" };
        case "shortcut":
            return {
                kind: "shortcut",
                keys: Array.isArray(s.keys) ? s.keys.filter(Boolean) : [],
                mode: s.mode === "tap" ? "tap" : "hold",
            };
        case "mouse":
            return {
                kind: "mouse",
                button: s.mouse ?? "left",
                mode: s.mode === "tap" ? "tap" : "hold",
            };
        case "macro":
            return s.macroId ? { kind: "macro", macro_id: s.macroId } : { kind: "macro" };
        default:
            return { kind: "none" };
    }
}

// ---------- session & auto-save ----------

export function sessionParamsSignature(s) {
    if (!s) return "";
    const vr = s.vdd_resolution ?? DEFAULT_RESOLUTION;
    const dr = normalizeDuplicateResolution(s.duplicate_resolution);
    const extendGpu = (s.topology ?? "extend") === "extend" ? normalizeGpuName(s.vdd_gpu) : null;
    return JSON.stringify([
        vr.width,
        vr.height,
        dr.mode,
        dr.mode === "fixed" ? dr.width : null,
        dr.mode === "fixed" ? dr.height : null,
        s.target_monitor ?? null,
        extendGpu,
        s.fps,
        s.codec,
        s.bitrate_bps,
        s.hud_enabled !== false,
    ]);
}

/**
 * Re-evaluate only the Extend-scoped GPU slot of a serialized session signature
 * when display topology changes live, without disturbing any other pending edits.
 */
export function rebaseSessionSigForTopology(sig, topology, vddGpu) {
    if (!sig) return sig;
    try {
        const arr = JSON.parse(sig);
        if (!Array.isArray(arr) || arr.length < 11) return sig;
        arr[6] = (topology ?? "extend") === "extend" ? normalizeGpuName(vddGpu) : null;
        return JSON.stringify(arr);
    } catch {
        return sig;
    }
}

export function computeAutoSaveKey(s, slots) {
    if (!s) return "";
    const { topology: _ignored, macros, ...rest } = s;
    return JSON.stringify({
        settings: {
            ...rest,
            macros: Array.isArray(macros) ? macros.map(serializeMacroDef) : [],
        },
        slots,
    });
}
