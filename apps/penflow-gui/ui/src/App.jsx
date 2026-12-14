import React, { useEffect, useState, useCallback, useRef, useMemo } from "react";
import {
    Button,
    Checkbox,
    Input,
    Switch,
    Dropdown,
    Option,
    SpinButton,
    Slider,
    Text,
    MessageBar,
    MessageBarBody,
    MessageBarTitle,
    MessageBarActions,
    Spinner,
    Tooltip,
    makeStyles,
    mergeClasses,
    tokens,
    shorthands,
} from "@fluentui/react-components";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { resolveLanguage, translator } from "./i18n.js";
import PressureCurveEditor, {
    DEFAULT_PRESSURE_CURVE,
    CURVE_PRESETS,
    curvePresetKey,
    normalizeCurve,
} from "./PressureCurveEditor.jsx";
import pkg from "../package.json";

// Surfaces are translucent so the window's Mica backdrop shows through
// (opaque on Windows 10, where there is no Mica).
const CARD_BG = "rgba(255, 255, 255, 0.045)";
const RAIL_BG = "rgba(0, 0, 0, 0.22)";

const useStyles = makeStyles({
    shell: {
        display: "grid",
        gridTemplateColumns: "200px minmax(0, 1fr)",
        height: "100vh",
        color: tokens.colorNeutralForeground1,
    },
    rail: {
        backgroundColor: RAIL_BG,
        display: "flex",
        flexDirection: "column",
        gap: "2px",
        ...shorthands.padding("24px", "8px", "12px"),
    },
    navItem: {
        position: "relative",
        display: "flex",
        alignItems: "center",
        gap: "12px",
        height: "40px",
        ...shorthands.padding("0", "12px"),
        ...shorthands.border("0"),
        ...shorthands.borderRadius("6px"),
        backgroundColor: "transparent",
        color: tokens.colorNeutralForeground2,
        fontSize: "14px",
        fontFamily: "inherit",
        textAlign: "left",
        cursor: "pointer",
        ":hover": { backgroundColor: "rgba(255, 255, 255, 0.06)" },
    },
    navItemOn: {
        backgroundColor: "rgba(255, 255, 255, 0.08)",
        color: tokens.colorNeutralForeground1,
        "::before": {
            content: '""',
            position: "absolute",
            left: "0",
            top: "12px",
            width: "3px",
            height: "16px",
            ...shorthands.borderRadius("2px"),
            backgroundColor: tokens.colorBrandForeground1,
        },
    },
    railStatus: {
        marginTop: "auto",
        display: "flex",
        alignItems: "center",
        gap: "8px",
        ...shorthands.padding("8px", "12px"),
        color: tokens.colorNeutralForeground2,
        fontSize: "13px",
    },
    dot: {
        width: "8px",
        height: "8px",
        ...shorthands.borderRadius("50%"),
        flexShrink: 0,
    },
    main: {
        overflowY: "auto",
        ...shorthands.padding("24px", "28px"),
        display: "flex",
        flexDirection: "column",
        gap: "14px",
    },
    pageTitle: {
        margin: "0 0 2px",
        fontSize: "22px",
        fontWeight: 600,
    },
    intro: {
        margin: "-6px 0 0",
        color: tokens.colorNeutralForeground2,
    },
    card: {
        backgroundColor: CARD_BG,
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        ...shorthands.borderRadius("8px"),
        ...shorthands.padding("4px", "20px"),
    },
    hero: {
        display: "flex",
        alignItems: "center",
        gap: "16px",
        ...shorthands.padding("18px", "20px"),
    },
    heroIcon: {
        width: "48px",
        height: "48px",
        flexShrink: 0,
        ...shorthands.borderRadius("10px"),
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
    },
    heroText: { flex: 1, minWidth: 0 },
    heroTitle: { fontSize: "18px", fontWeight: 600 },
    heroSub: {
        marginTop: "2px",
        color: tokens.colorNeutralForeground2,
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
    },
    pauseBtn: {
        backgroundColor: "#f3f3f3",
        color: "#1b1b1b",
        ...shorthands.borderColor("#f3f3f3"),
        ":hover": { backgroundColor: "#e6e6e6", color: "#1b1b1b", ...shorthands.borderColor("#e6e6e6") },
        ":hover:active": { backgroundColor: "#dadada", color: "#1b1b1b" },
    },
    tiles: {
        display: "grid",
        gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
        gap: "12px",
    },
    tile: {
        backgroundColor: CARD_BG,
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        ...shorthands.borderRadius("8px"),
        ...shorthands.padding("14px", "16px"),
        minWidth: 0,
    },
    tileLabel: { fontSize: "12px", color: tokens.colorNeutralForeground3 },
    tileValue: {
        marginTop: "6px",
        fontSize: "15px",
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
    },
    row: {
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "16px",
        minHeight: "58px",
        ...shorthands.padding("8px", "0"),
        boxSizing: "border-box",
        ...shorthands.borderBottom("1px", "solid", tokens.colorNeutralStroke2),
        ":last-child": { ...shorthands.borderBottom("0") },
    },
    rowText: { minWidth: 0 },
    rowDesc: {
        marginTop: "2px",
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
    },
    rowControl: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexShrink: 0,
    },
    seg: {
        display: "inline-flex",
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        ...shorthands.borderRadius("6px"),
        overflow: "hidden",
    },
    segBtn: {
        minWidth: "64px",
        height: "32px",
        ...shorthands.padding("0", "14px"),
        ...shorthands.border("0"),
        backgroundColor: "transparent",
        color: tokens.colorNeutralForeground2,
        fontFamily: "inherit",
        fontSize: "14px",
        cursor: "pointer",
        ":hover": { backgroundColor: "rgba(255, 255, 255, 0.06)" },
        ":not(:first-child)": { ...shorthands.borderLeft("1px", "solid", tokens.colorNeutralStroke1) },
    },
    segBtnCompact: {
        minWidth: "48px",
        height: "28px",
        ...shorthands.padding("0", "10px"),
        fontSize: "12px",
    },
    segBtnOn: {
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
        ":hover": { backgroundColor: tokens.colorBrandBackground2Hover },
    },
    dropdown: { minWidth: "160px" },
    dropdownCompact: { minWidth: "136px" },
    spin: { width: "96px" },
    times: { color: tokens.colorNeutralForeground3 },
    slider: { width: "200px" },
    sliderValue: { width: "76px", textAlign: "right" },
    footer: {
        marginTop: "auto",
        display: "flex",
        alignItems: "center",
        gap: "18px",
        flexWrap: "wrap",
        color: tokens.colorNeutralForeground2,
        fontSize: "13px",
    },
    footerItem: { display: "flex", alignItems: "center", gap: "6px" },
    footerEnd: { marginLeft: "auto" },
    // Pen buttons & macros.
    bindingBlock: {
        ...shorthands.padding("8px", "0"),
        ...shorthands.borderBottom("1px", "solid", tokens.colorNeutralStroke2),
        ":last-child": { ...shorthands.borderBottom("0") },
    },
    bindingMainRow: {
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "16px",
        minHeight: "42px",
    },
    bindingLabel: { width: "110px", flexShrink: 0 },
    bindingControls: {
        flex: 1,
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexWrap: "wrap",
    },
    modBtn: {
        height: "28px",
        ...shorthands.padding("0", "10px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "transparent",
        color: tokens.colorNeutralForeground2,
        fontFamily: "inherit",
        fontSize: "12px",
        cursor: "pointer",
        ":hover": { backgroundColor: "rgba(255, 255, 255, 0.06)" },
        ":disabled": { opacity: 0.4, cursor: "default" },
    },
    iconBtn: {
        width: "26px",
        height: "26px",
        ...shorthands.padding("0"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "transparent",
        color: tokens.colorNeutralForeground2,
        fontFamily: "inherit",
        fontSize: "12px",
        cursor: "pointer",
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        ":hover": { backgroundColor: "rgba(255, 255, 255, 0.06)" },
        ":disabled": { opacity: 0.35, cursor: "default" },
    },
    keyCapture: {
        minWidth: "136px",
        height: "28px",
        ...shorthands.padding("0", "10px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "rgba(0, 0, 0, 0.24)",
        color: tokens.colorNeutralForeground1,
        fontFamily: "'Cascadia Mono', Consolas, monospace",
        fontSize: "12px",
        cursor: "pointer",
        textAlign: "left",
        ":hover": {
            ...shorthands.borderColor(tokens.colorBrandStroke1),
            backgroundColor: "rgba(255, 255, 255, 0.06)",
        },
    },
    keyCaptureActive: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
    },
    keyCaptureEmpty: { color: tokens.colorNeutralForeground3, fontFamily: "inherit" },
    shortcutNestedPanel: {
        marginTop: "4px",
        marginBottom: "4px",
        marginLeft: "30px",
        ...shorthands.padding("10px", "12px"),
        ...shorthands.borderRadius("6px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        backgroundColor: "rgba(0, 0, 0, 0.22)",
        display: "flex",
        flexDirection: "column",
        gap: "8px",
    },
    shortcutPreviewRow: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        minHeight: "26px",
        paddingBottom: "6px",
        borderBottom: `1px solid ${tokens.colorNeutralStroke2}`,
    },
    shortcutChips: {
        display: "flex",
        alignItems: "center",
        flexWrap: "wrap",
        gap: "6px",
        flex: 1,
        minWidth: 0,
    },
    keyChip: {
        display: "inline-flex",
        alignItems: "center",
        gap: "5px",
        ...shorthands.padding("2px", "8px"),
        ...shorthands.borderRadius("4px"),
        ...shorthands.border("1px", "solid", tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
        fontFamily: "'Cascadia Mono', Consolas, monospace",
        fontSize: "12px",
    },
    keyChipRemove: {
        ...shorthands.border("none"),
        ...shorthands.padding("0", "2px"),
        backgroundColor: "transparent",
        color: "inherit",
        cursor: "pointer",
        fontSize: "11px",
        opacity: 0.8,
        ":hover": { opacity: 1 },
    },
    shortcutSectionLabel: {
        fontSize: "11px",
        fontWeight: 600,
        textTransform: "uppercase",
        letterSpacing: "0.04em",
        color: tokens.colorNeutralForeground3,
        marginBottom: "4px",
    },
    modifierGrid: {
        display: "grid",
        gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
        gap: "2px 8px",
    },
    shortcutFilterRow: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexWrap: "wrap",
    },
    catPills: {
        display: "flex",
        alignItems: "center",
        gap: "4px",
        flexWrap: "wrap",
    },
    catPill: {
        height: "24px",
        ...shorthands.padding("0", "8px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "rgba(255, 255, 255, 0.03)",
        color: tokens.colorNeutralForeground2,
        fontFamily: "inherit",
        fontSize: "11px",
        cursor: "pointer",
        ":hover": { backgroundColor: "rgba(255, 255, 255, 0.08)" },
    },
    catPillOn: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
    },
    inlineKeyScroll: {
        maxHeight: "184px",
        overflowY: "auto",
        display: "flex",
        flexDirection: "column",
        gap: "10px",
        paddingRight: "4px",
    },
    keyGroupTitle: {
        fontSize: "11px",
        fontWeight: 600,
        color: tokens.colorNeutralForeground3,
        marginBottom: "4px",
    },
    keyGrid: {
        display: "grid",
        gridTemplateColumns: "repeat(auto-fill, minmax(104px, 1fr))",
        gap: "5px",
    },
    keyOptionBtn: {
        display: "flex",
        alignItems: "center",
        gap: "6px",
        ...shorthands.padding("5px", "7px"),
        ...shorthands.borderRadius("4px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        backgroundColor: "rgba(255, 255, 255, 0.03)",
        color: tokens.colorNeutralForeground1,
        fontSize: "12px",
        cursor: "pointer",
        textAlign: "left",
        ":hover": {
            backgroundColor: "rgba(255, 255, 255, 0.08)",
            ...shorthands.borderColor(tokens.colorNeutralStroke1),
        },
    },
    keyOptionBtnSelected: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
    },
    keyOptionBox: {
        width: "13px",
        height: "13px",
        ...shorthands.borderRadius("3px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        fontSize: "9px",
        flexShrink: 0,
    },
    keyOptionBoxSelected: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground,
        color: tokens.colorNeutralForegroundOnBrand,
    },
    keyOptionText: {
        display: "flex",
        flexDirection: "column",
        minWidth: 0,
    },
    keyOptionToken: {
        fontFamily: "'Cascadia Mono', Consolas, monospace",
        fontSize: "12px",
        lineHeight: "14px",
    },
    keyOptionDesc: {
        fontSize: "10px",
        color: tokens.colorNeutralForeground3,
        whiteSpace: "nowrap",
        overflow: "hidden",
        textOverflow: "ellipsis",
    },
    macroBadge: {
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
        ...shorthands.padding("2px", "8px"),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "rgba(255, 255, 255, 0.05)",
    },
    macroPanel: {
        marginTop: "8px",
        marginLeft: "126px",
        ...shorthands.padding("10px", "12px"),
        ...shorthands.borderRadius("6px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        backgroundColor: "rgba(0, 0, 0, 0.16)",
        display: "flex",
        flexDirection: "column",
        gap: "8px",
    },
    macroStepRow: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexWrap: "wrap",
    },
    macroStepIdx: {
        width: "22px",
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
        textAlign: "right",
        flexShrink: 0,
    },
    macroStepActions: {
        marginLeft: "auto",
        display: "flex",
        alignItems: "center",
        gap: "4px",
    },
    macroAddBar: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexWrap: "wrap",
        paddingTop: "2px",
    },
    note: { fontSize: "13px", color: tokens.colorNeutralForeground2 },
    // MessageBar text is one line by default; let long messages wrap.
    wrap: { whiteSpace: "normal", wordBreak: "break-word" },
    about: {
        display: "flex",
        alignItems: "center",
        gap: "12px",
        ...shorthands.padding("14px", "20px"),
    },
});

// ---------- icons (inline so we don't pull in @fluentui/react-icons) ----------

const Svg = ({ size = 18, children, ...rest }) => (
    <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        {...rest}
    >
        {children}
    </svg>
);
const TabletIcon = (p) => (
    <Svg {...p}>
        <rect x="5" y="3" width="14" height="18" rx="2" />
        <path d="M11 18h2" />
    </Svg>
);
const MonitorIcon = (p) => (
    <Svg {...p}>
        <rect x="3" y="4" width="18" height="12" rx="2" />
        <path d="M8 20h8M12 16v4" />
    </Svg>
);
const PenIcon = (p) => (
    <Svg {...p}>
        <path d="M4 20l4-1 11-11-3-3L5 16z" />
        <path d="M14 6l3 3" />
    </Svg>
);
const SlidersIcon = (p) => (
    <Svg {...p}>
        <path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12" />
        <circle cx="16" cy="6" r="2" />
        <circle cx="10" cy="12" r="2" />
        <circle cx="18" cy="18" r="2" />
    </Svg>
);
const ReconnectIcon = (p) => (
    <Svg size={16} strokeWidth="1.8" {...p}>
        <path d="M20 11a8 8 0 1 0-2.3 5.7" />
        <path d="M20 5v6h-6" />
    </Svg>
);
const CheckIcon = () => (
    <Svg size={14} strokeWidth="2.2" stroke="#6ccb5f">
        <path d="M5 12l5 5 9-10" />
    </Svg>
);

// ---------- constants and helpers ----------

const MODIFIER_ITEMS = [
    { token: "LCtrl", label: "LCtrl", desc: "Left Control" },
    { token: "RCtrl", label: "RCtrl", desc: "Right Control" },
    { token: "LShift", label: "LShift", desc: "Left Shift" },
    { token: "RShift", label: "RShift", desc: "Right Shift" },
    { token: "LAlt", label: "LAlt", desc: "Left Alt" },
    { token: "RAlt", label: "RAlt", desc: "Right Alt" },
    { token: "LWin", label: "LWin", desc: "Left Windows" },
    { token: "RWin", label: "RWin", desc: "Right Windows" },
];

const MOD_ORDER = [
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

const LEGACY_MOD_TO_LEFT = {
    Ctrl: "LCtrl",
    Shift: "LShift",
    Alt: "LAlt",
    Win: "LWin",
};

const KEY_GROUPS = [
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
            { token: "NumpadSubtract", label: "NumpadSubtract", desc: "Num -", search: "numpadsubtract num - minus" },
            { token: "NumpadMultiply", label: "NumpadMultiply", desc: "Num *", search: "numpadmultiply num * multiply" },
            { token: "NumpadDivide", label: "NumpadDivide", desc: "Num /", search: "numpaddivide num / divide" },
            { token: "NumpadDecimal", label: "NumpadDecimal", desc: "Num .", search: "numpaddecimal num . decimal" },
        ],
    },
    {
        id: "system",
        labelKey: "keyCatSystem",
        items: [
            { token: "CapsLock", label: "CapsLock", desc: "Caps", search: "capslock caps" },
            { token: "NumLock", label: "NumLock", search: "numlock" },
            { token: "ScrollLock", label: "ScrollLock", search: "scrolllock scroll" },
            { token: "PrintScreen", label: "PrintScreen", desc: "PrtSc", search: "printscreen prtsc snapshot" },
            { token: "Pause", label: "Pause", desc: "Break", search: "pause break" },
        ],
    },
];

const MAX_MACRO_STEPS = 64;
const DEFAULT_RESOLUTION = { width: 2880, height: 1800 };
const RESOLUTION_PRESETS = [
    { key: "2880x1800", width: 2880, height: 1800, native: true },
    { key: "2560x1600", width: 2560, height: 1600 },
    { key: "1920x1200", width: 1920, height: 1200 },
    { key: "1920x1080", width: 1920, height: 1080 },
    { key: "1600x1000", width: 1600, height: 1000 },
    { key: "1280x800", width: 1280, height: 800 },
];

function resolutionKey(r) {
    const key = `${r.width}x${r.height}`;
    return RESOLUTION_PRESETS.some((p) => p.key === key) ? key : "custom";
}

function presetLabel(p, t) {
    return `${p.width}×${p.height}${p.native ? ` (${t("native")})` : ""}`;
}

function numericSpinValue(data) {
    const raw = data.value ?? data.displayValue;
    const value = typeof raw === "number" ? raw : Number(raw);
    return Number.isFinite(value) ? Math.round(value) : null;
}

/** "waiting" covers listening and disconnected: both wait for the tablet. */
function phase(state) {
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

const PHASE_COLOR = {
    connected: "#6ccb5f",
    waiting: "#e8b44c",
    connecting: "#e8b44c",
    preparing: "#a0a0a0",
    stopped: "#a0a0a0",
    error: "#f1707b",
};

function splitKeySpecToKeys(spec) {
    const parts = (spec || "").split("+").map((x) => x.trim()).filter(Boolean);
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

function normalizeMacroStep(step) {
    if (!step || typeof step !== "object") return { op: "key_tap", key: "" };
    switch (step.op) {
        case "key_tap":
        case "key_down":
        case "key_up":
            return { op: step.op, key: step.key ?? "" };
        case "mouse_tap":
        case "mouse_down":
        case "mouse_up":
            return { op: step.op, button: step.button ?? "left" };
        case "delay_ms": {
            const ms = Number(step.ms);
            return { op: "delay_ms", ms: Number.isFinite(ms) ? Math.max(0, Math.min(5000, Math.round(ms))) : 50 };
        }
        default:
            return { op: "key_tap", key: "" };
    }
}

function serializeMacroStep(step) {
    switch (step.op) {
        case "key_tap":
        case "key_down":
        case "key_up":
            return { op: step.op, key: step.key ?? "" };
        case "mouse_tap":
        case "mouse_down":
        case "mouse_up":
            return { op: step.op, button: step.button ?? "left" };
        case "delay_ms": {
            const ms = Number(step.ms);
            return { op: "delay_ms", ms: Number.isFinite(ms) ? Math.max(0, Math.min(5000, Math.round(ms))) : 0 };
        }
        default:
            return { op: "delay_ms", ms: 0 };
    }
}

/** A Rust `Binding` value as editor state (normalizing legacy variants). */
function bindingToState(binding) {
    const s = { kind: "none", keys: [], mode: "hold", mouse: "left", steps: [] };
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
            s.steps = Array.isArray(binding.steps) ? binding.steps.slice(0, MAX_MACRO_STEPS).map(normalizeMacroStep) : [];
            break;
        case "barrel":
        case "eraser_toggle":
        case "none":
            s.kind = binding.kind;
            break;
    }
    return s;
}

function stateToBinding(s) {
    switch (s.kind) {
        case "none":
            return { kind: "none" };
        case "barrel":
            return { kind: "barrel" };
        case "eraser_toggle":
            return { kind: "eraser_toggle" };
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
            return {
                kind: "macro",
                steps: Array.isArray(s.steps) ? s.steps.slice(0, MAX_MACRO_STEPS).map(serializeMacroStep) : [],
            };
        default:
            return { kind: "none" };
    }
}

// ---------- small building blocks ----------

function Segmented({ label, value, options, onChange, compact = false, styles }) {
    return (
        <div role="radiogroup" aria-label={label} className={styles.seg}>
            {options.map((o) => (
                <button
                    key={o.value}
                    type="button"
                    role="radio"
                    aria-checked={value === o.value}
                    className={mergeClasses(
                        styles.segBtn,
                        compact && styles.segBtnCompact,
                        value === o.value && styles.segBtnOn,
                    )}
                    onClick={() => onChange(o.value)}
                >
                    {o.label}
                </button>
            ))}
        </div>
    );
}

function Row({ title, desc, children, styles }) {
    return (
        <div className={styles.row}>
            <div className={styles.rowText}>
                <div>{title}</div>
                {desc && <div className={styles.rowDesc}>{desc}</div>}
            </div>
            <div className={styles.rowControl}>{children}</div>
        </div>
    );
}

function SwitchRow({ title, desc, checked, onChange, styles }) {
    return (
        <Row title={title} desc={desc} styles={styles}>
            <Switch aria-label={title} checked={checked} onChange={(_, d) => onChange(d.checked)} />
        </Row>
    );
}

function ShortcutEditorPanel({
    mode = "chord",
    keys = [],
    value = "",
    onChange,
    nested = false,
    t,
    styles,
}) {
    const [query, setQuery] = useState("");
    const [activeCat, setActiveCat] = useState("all");

    const currentTokens = mode === "chord" ? keys : value ? [value] : [];

    const selectedMods = useMemo(() => {
        const set = new Set();
        for (const raw of currentTokens) {
            const mapped = LEGACY_MOD_TO_LEFT[raw] ?? raw;
            if (MODIFIER_ITEMS.some((m) => m.token === mapped)) {
                set.add(mapped);
            }
        }
        return set;
    }, [currentTokens]);

    const selectedKeys = useMemo(
        () => currentTokens.filter((k) => !MOD_ORDER.includes(k)),
        [currentTokens],
    );

    const emitCombo = (nextModsSet, nextKeysList) => {
        const orderedMods = MODIFIER_ITEMS.map((m) => m.token).filter((tok) => nextModsSet.has(tok));
        onChange([...orderedMods, ...nextKeysList]);
    };

    const toggleModifier = (token, checked) => {
        if (mode === "single") {
            onChange(checked ? token : "");
            return;
        }
        const nextMods = new Set(selectedMods);
        if (checked) nextMods.add(token);
        else nextMods.delete(token);
        emitCombo(nextMods, selectedKeys);
    };

    const toggleKey = (token) => {
        if (mode === "single") {
            onChange(value === token ? "" : token);
            return;
        }
        const nextKeys = selectedKeys.includes(token)
            ? selectedKeys.filter((k) => k !== token)
            : [...selectedKeys, token];
        emitCombo(selectedMods, nextKeys);
    };

    const orderedDisplayTokens = [
        ...MODIFIER_ITEMS.map((m) => m.token).filter((tok) => selectedMods.has(tok)),
        ...selectedKeys,
    ];

    const filteredGroups = useMemo(() => {
        const q = query.trim().toLowerCase();
        return KEY_GROUPS.filter((g) => activeCat === "all" || g.id === activeCat)
            .map((g) => ({
                ...g,
                items: q
                    ? g.items.filter(
                        (item) =>
                            item.token.toLowerCase().includes(q) ||
                            item.label.toLowerCase().includes(q) ||
                            (item.desc && item.desc.toLowerCase().includes(q)) ||
                            (item.search && item.search.toLowerCase().includes(q)),
                    )
                    : g.items,
            }))
            .filter((g) => g.items.length > 0);
    }, [query, activeCat]);

    return (
        <div className={nested ? styles.shortcutNestedPanel : styles.macroPanel}>
            {mode === "chord" && (
                <div className={styles.shortcutPreviewRow}>
                    <div className={styles.shortcutChips}>
                        {orderedDisplayTokens.length === 0 ? (
                            <span className={styles.rowDesc}>{t("shortcutEmptyPreview")}</span>
                        ) : (
                            orderedDisplayTokens.map((tok) => {
                                const isMod = selectedMods.has(tok);
                                return (
                                    <span key={tok} className={styles.keyChip}>
                                        <span>{tok}</span>
                                        <button
                                            type="button"
                                            className={styles.keyChipRemove}
                                            aria-label={`${t("clear")} ${tok}`}
                                            onClick={() =>
                                                isMod ? toggleModifier(tok, false) : toggleKey(tok)
                                            }
                                        >
                                            ✕
                                        </button>
                                    </span>
                                );
                            })
                        )}
                    </div>
                    {orderedDisplayTokens.length > 0 && (
                        <button
                            type="button"
                            className={styles.modBtn}
                            onClick={() => onChange([])}
                        >
                            {t("clear")}
                        </button>
                    )}
                </div>
            )}

            <div>
                <div className={styles.shortcutSectionLabel}>{t("shortcutModifiers")}</div>
                <div className={styles.modifierGrid}>
                    {MODIFIER_ITEMS.map((m) => (
                        <Checkbox
                            key={m.token}
                            size="medium"
                            checked={selectedMods.has(m.token)}
                            onChange={(_, d) => toggleModifier(m.token, Boolean(d.checked))}
                            label={
                                <span
                                    style={{
                                        fontFamily: "'Cascadia Mono', Consolas, monospace",
                                        fontSize: "12px",
                                    }}
                                >
                                    {m.label}
                                </span>
                            }
                        />
                    ))}
                </div>
            </div>

            <div className={styles.shortcutFilterRow}>
                <Input
                    size="small"
                    style={{ width: "220px" }}
                    placeholder={t("shortcutSearchPlaceholder")}
                    value={query}
                    onChange={(_, d) => setQuery(d.value)}
                    contentAfter={
                        query ? (
                            <button
                                type="button"
                                className={styles.keyChipRemove}
                                aria-label={t("clear")}
                                onClick={() => setQuery("")}
                            >
                                ✕
                            </button>
                        ) : undefined
                    }
                />
                <div className={styles.catPills}>
                    <button
                        type="button"
                        className={mergeClasses(styles.catPill, activeCat === "all" && styles.catPillOn)}
                        onClick={() => setActiveCat("all")}
                    >
                        {t("keyCatAll")}
                    </button>
                    {KEY_GROUPS.map((g) => (
                        <button
                            key={g.id}
                            type="button"
                            className={mergeClasses(styles.catPill, activeCat === g.id && styles.catPillOn)}
                            onClick={() => setActiveCat(g.id)}
                        >
                            {t(g.labelKey)}
                        </button>
                    ))}
                </div>
            </div>

            <div className={styles.inlineKeyScroll}>
                {filteredGroups.length === 0 ? (
                    <div className={styles.rowDesc}>{t("shortcutNoMatches")}</div>
                ) : (
                    filteredGroups.map((group) => (
                        <div key={group.id}>
                            {activeCat === "all" && (
                                <div className={styles.keyGroupTitle}>{t(group.labelKey)}</div>
                            )}
                            <div className={styles.keyGrid}>
                                {group.items.map((item) => {
                                    const active = selectedKeys.includes(item.token);
                                    return (
                                        <button
                                            key={item.token}
                                            type="button"
                                            aria-pressed={active}
                                            className={mergeClasses(
                                                styles.keyOptionBtn,
                                                active && styles.keyOptionBtnSelected,
                                            )}
                                            onClick={() => toggleKey(item.token)}
                                        >
                                            <span
                                                className={mergeClasses(
                                                    styles.keyOptionBox,
                                                    active && styles.keyOptionBoxSelected,
                                                )}
                                            >
                                                {active ? "✓" : ""}
                                            </span>
                                            <span className={styles.keyOptionText}>
                                                <span className={styles.keyOptionToken}>{item.label}</span>
                                                {item.desc && (
                                                    <span className={styles.keyOptionDesc}>{item.desc}</span>
                                                )}
                                            </span>
                                        </button>
                                    );
                                })}
                            </div>
                        </div>
                    ))
                )}
            </div>
        </div>
    );
}

function curvesEqual(a, b) {
    const eps = 1e-4;
    return (
        Math.abs(a.x1 - b.x1) < eps &&
        Math.abs(a.y1 - b.y1) < eps &&
        Math.abs(a.x2 - b.x2) < eps &&
        Math.abs(a.y2 - b.y2) < eps &&
        Math.abs(a.input_min - b.input_min) < eps &&
        Math.abs(a.input_max - b.input_max) < eps &&
        Math.abs(a.output_min - b.output_min) < eps &&
        Math.abs(a.output_max - b.output_max) < eps
    );
}

// ---------- pages ----------

function HomePage({ ctx }) {
    const { t, styles, status, settings, setSettings, lastError, onToggle, onConnect } = ctx;
    const ph = phase(status);
    const heroTitle = {
        connected: t("heroConnected"),
        waiting: t("heroWaiting"),
        preparing: t("heroPreparing"),
        connecting: t("heroConnecting"),
        stopped: t("heroStopped"),
        error: t("heroError"),
    }[ph];
    const heroSub = {
        connected: [`${status.device_width}×${status.device_height}`, status.peer, status.pen && t("penVia", { pen: status.pen })]
            .filter(Boolean).join(" · "),
        waiting: t("subWaiting"),
        preparing: t("subPreparing"),
        connecting: status.peer ?? "",
        stopped: t("subStopped"),
        error: t("subError"),
    }[ph];
    const iconColors = {
        connected: ["#233a22", "#8fdc84"],
        error: ["#3d2226", "#f1909a"],
    }[ph] ?? ["rgba(255,255,255,0.07)", tokens.colorNeutralForeground2];
    // Pause while running (including retrying after an error), Resume when
    // paused, nothing to press while starting up.
    const actionable = ph === "connected" || ph === "error" || ph === "waiting" || ph === "stopped";
    const isDuplicate = settings.topology === "duplicate";
    const screenOff = isDuplicate && settings.screen_off === true;
    const res = settings.vdd_resolution ?? DEFAULT_RESOLUTION;

    return (
        <>
            <h1 className={styles.pageTitle}>{t("navHome")}</h1>
            <ctx.Banners />
            <section className={mergeClasses(styles.card, styles.hero)}>
                <div
                    className={styles.heroIcon}
                    style={{ backgroundColor: iconColors[0], color: iconColors[1] }}
                >
                    {ph === "preparing" || ph === "connecting"
                        ? <Spinner size="small" />
                        : <TabletIcon size={24} />}
                </div>
                <div className={styles.heroText}>
                    <div className={styles.heroTitle}>{heroTitle}</div>
                    <div className={styles.heroSub} title={heroSub}>{heroSub}</div>
                </div>
                {ph === "connected" && (
                    <Tooltip content={t("reconnectTip")} relationship="description" withArrow>
                        <Button
                            appearance="secondary"
                            icon={<ReconnectIcon />}
                            aria-label={t("reconnect")}
                            onClick={onConnect}
                        />
                    </Tooltip>
                )}
                {actionable && (
                    <Button
                        appearance={ph === "stopped" ? "primary" : "secondary"}
                        className={ph === "connected" ? styles.pauseBtn : undefined}
                        onClick={onToggle}
                    >
                        {ph === "stopped" ? t("resume") : t("pause")}
                    </Button>
                )}
            </section>
            {lastError && (
                <MessageBar intent="error">
                    <MessageBarBody>
                        <MessageBarTitle>
                            {status.state === "error" ? t("errorTitle") : t("lastErrorTitle")}
                        </MessageBarTitle>
                        <span className={styles.wrap}>{lastError}</span>
                    </MessageBarBody>
                </MessageBar>
            )}
            <div className={styles.tiles}>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileVideo")}</div>
                    <div className={styles.tileValue}>
                        {screenOff
                            ? t("videoOff")
                            : `${isDuplicate ? t("primaryMonitor") : `${res.width}×${res.height}`} · ${settings.fps} fps`}
                    </div>
                </div>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileCodec")}</div>
                    <div className={styles.tileValue}>
                        {screenOff
                            ? "—"
                            : `${settings.codec === "hevc" ? "HEVC" : "H.264"} · ${Math.round(settings.bitrate_bps / 1_000_000)} Mbps`}
                    </div>
                </div>
            </div>
            <section className={styles.card}>
                <Row
                    title={t("mode")}
                    desc={isDuplicate ? t("duplicateDesc") : t("extendDesc")}
                    styles={styles}
                >
                    <Segmented
                        label={t("mode")}
                        value={settings.topology ?? "extend"}
                        options={[
                            { value: "extend", label: t("extend") },
                            { value: "duplicate", label: t("duplicate") },
                        ]}
                        onChange={(v) => setSettings({ ...settings, topology: v })}
                        styles={styles}
                    />
                </Row>
                {isDuplicate && (
                    <SwitchRow
                        title={t("blockTouch")}
                        desc={t("blockTouchDesc")}
                        checked={settings.disable_touch === true}
                        onChange={(v) => setSettings({ ...settings, disable_touch: v })}
                        styles={styles}
                    />
                )}
            </section>
            <ctx.Footer />
        </>
    );
}

function DisplayPage({ ctx }) {
    const { t, styles, settings, setSettings, onConnect } = ctx;
    const isDuplicate = settings.topology === "duplicate";
    const screenOff = isDuplicate && settings.screen_off === true;
    const res = settings.vdd_resolution ?? DEFAULT_RESOLUTION;
    const resKey = resolutionKey(res);
    const resPreset = RESOLUTION_PRESETS.find((p) => p.key === resKey);
    const resLabel = resPreset ? presetLabel(resPreset, t) : t("custom");
    const mbps = Math.round(settings.bitrate_bps / 1_000_000);
    const setRes = (next) => setSettings({ ...settings, vdd_resolution: next });

    return (
        <>
            <h1 className={styles.pageTitle}>{t("navDisplay")}</h1>
            <ctx.Banners />
            <section className={styles.card}>
                <Row
                    title={t("mode")}
                    desc={isDuplicate ? t("duplicateDesc") : t("extendDesc")}
                    styles={styles}
                >
                    <Segmented
                        label={t("mode")}
                        value={settings.topology ?? "extend"}
                        options={[
                            { value: "extend", label: t("extend") },
                            { value: "duplicate", label: t("duplicate") },
                        ]}
                        onChange={(v) => setSettings({ ...settings, topology: v })}
                        styles={styles}
                    />
                </Row>
                {!isDuplicate && (
                    <Row title={t("resolution")} desc={t("resolutionDesc")} styles={styles}>
                        <Dropdown
                            aria-label={t("resolution")}
                            className={styles.dropdown}
                            value={resLabel}
                            selectedOptions={[resKey]}
                            onOptionSelect={(_, d) => {
                                const p = RESOLUTION_PRESETS.find((x) => x.key === d.optionValue);
                                if (p) setRes({ width: p.width, height: p.height });
                                else if (resKey !== "custom") setRes({ width: res.width - 2, height: res.height });
                            }}
                        >
                            {RESOLUTION_PRESETS.map((p) => (
                                <Option key={p.key} value={p.key}>{presetLabel(p, t)}</Option>
                            ))}
                            <Option value="custom">{t("custom")}</Option>
                        </Dropdown>
                    </Row>
                )}
                {!isDuplicate && resKey === "custom" && (
                    <Row title={t("custom")} styles={styles}>
                        <SpinButton
                            aria-label={t("width")}
                            className={styles.spin}
                            value={res.width}
                            min={640}
                            max={7680}
                            step={2}
                            onChange={(_, d) => {
                                const v = numericSpinValue(d);
                                if (v !== null) setRes({ ...res, width: v });
                            }}
                        />
                        <span className={styles.times}>×</span>
                        <SpinButton
                            aria-label={t("height")}
                            className={styles.spin}
                            value={res.height}
                            min={480}
                            max={4320}
                            step={2}
                            onChange={(_, d) => {
                                const v = numericSpinValue(d);
                                if (v !== null) setRes({ ...res, height: v });
                            }}
                        />
                    </Row>
                )}
                {isDuplicate && (
                    <>
                        <SwitchRow
                            title={t("screenOff")}
                            desc={t("screenOffDesc")}
                            checked={settings.screen_off === true}
                            onChange={(v) => setSettings({ ...settings, screen_off: v })}
                            styles={styles}
                        />
                        <SwitchRow
                            title={t("blockTouch")}
                            desc={t("blockTouchDesc")}
                            checked={settings.disable_touch === true}
                            onChange={(v) => setSettings({ ...settings, disable_touch: v })}
                            styles={styles}
                        />
                    </>
                )}
            </section>
            {!screenOff && (
                <section className={styles.card}>
                    <Row title={t("fps")} styles={styles}>
                        <Segmented
                            label={t("fps")}
                            value={String(settings.fps)}
                            options={["60", "90", "120"].map((v) => ({ value: v, label: v }))}
                            onChange={(v) => setSettings({ ...settings, fps: Number(v) })}
                            styles={styles}
                        />
                    </Row>
                    <Row title={t("codec")} desc={t("codecDesc")} styles={styles}>
                        <Segmented
                            label={t("codec")}
                            value={settings.codec}
                            options={[
                                { value: "hevc", label: "HEVC" },
                                { value: "h264", label: "H.264" },
                            ]}
                            onChange={(v) => setSettings({ ...settings, codec: v })}
                            styles={styles}
                        />
                    </Row>
                    <Row title={t("bitrate")} styles={styles}>
                        <Slider
                            aria-label={t("bitrate")}
                            className={styles.slider}
                            min={5}
                            max={200}
                            step={5}
                            value={Math.min(200, Math.max(5, mbps))}
                            onChange={(_, d) => setSettings({ ...settings, bitrate_bps: d.value * 1_000_000 })}
                        />
                        <span className={styles.sliderValue}>{mbps} Mbps</span>
                    </Row>
                </section>
            )}
            {isDuplicate && <Text className={styles.note}>{t("duplicateNote")}</Text>}
            <div className={styles.footer}>
                <span>{t("applyNext")}</span>
                <Button className={styles.footerEnd} onClick={onConnect}>{t("reconnectNow")}</Button>
            </div>
        </>
    );
}

function BindingRow({ label, slot, onChange, t, styles }) {
    const [macroExpanded, setMacroExpanded] = useState(() => (slot.steps?.length ?? 0) === 0);
    const [shortcutExpanded, setShortcutExpanded] = useState(() => (slot.keys?.length ?? 0) === 0);
    const [expandedMacroStep, setExpandedMacroStep] = useState(null);

    const kinds = [
        ["none", t("kindNone")],
        ["shortcut", t("kindShortcut")],
        ["mouse", t("kindMouse")],
        ["macro", t("kindMacro")],
        ["barrel", t("kindBarrel")],
        ["eraser_toggle", t("kindEraser")],
    ];
    const kindLabel = (kinds.find(([k]) => k === slot.kind) ?? [null, slot.kind])[1];

    const mouseButtons = [
        ["left", t("mouseLeft")],
        ["middle", t("mouseMiddle")],
        ["right", t("mouseRight")],
        ["x1", t("mouseX1")],
        ["x2", t("mouseX2")],
    ];
    const mouseLabel = (mouseButtons.find(([b]) => b === slot.mouse) ?? mouseButtons[0])[1];

    const macroOps = [
        ["key_tap", t("macroStepKeyTap")],
        ["key_down", t("macroStepKeyDown")],
        ["key_up", t("macroStepKeyUp")],
        ["mouse_tap", t("macroStepMouseTap")],
        ["mouse_down", t("macroStepMouseDown")],
        ["mouse_up", t("macroStepMouseUp")],
        ["delay_ms", t("macroStepDelay")],
    ];

    const steps = slot.steps ?? [];
    const setSteps = (nextSteps) => onChange({ ...slot, steps: nextSteps.slice(0, MAX_MACRO_STEPS) });

    const updateStep = (idx, patch) => {
        const next = steps.map((st, i) => (i === idx ? { ...st, ...patch } : st));
        setSteps(next);
    };

    const changeStepOp = (idx, op) => {
        const cur = steps[idx];
        let nextStep;
        if (op === "delay_ms") {
            nextStep = { op, ms: cur?.ms ?? 50 };
        } else if (op.startsWith("mouse_")) {
            nextStep = { op, button: cur?.button ?? "left" };
        } else {
            nextStep = { op, key: cur?.key ?? "" };
        }
        if (op === "delay_ms" || op.startsWith("mouse_")) {
            setExpandedMacroStep((prev) => (prev === idx ? null : prev));
        }
        const next = steps.map((st, i) => (i === idx ? nextStep : st));
        setSteps(next);
    };

    const moveStep = (idx, dir) => {
        const target = idx + dir;
        if (target < 0 || target >= steps.length) return;
        const next = [...steps];
        [next[idx], next[target]] = [next[target], next[idx]];
        setExpandedMacroStep((prev) => {
            if (prev === idx) return target;
            if (prev === target) return idx;
            return prev;
        });
        setSteps(next);
    };

    const removeStep = (idx) => {
        setExpandedMacroStep((prev) => {
            if (prev === null) return null;
            if (prev === idx) return null;
            return prev > idx ? prev - 1 : prev;
        });
        setSteps(steps.filter((_, i) => i !== idx));
    };

    const addStep = (step) => {
        if (steps.length >= MAX_MACRO_STEPS) return;
        const nextIdx = steps.length;
        setSteps([...steps, step]);
        setMacroExpanded(true);
        if (step.op.startsWith("key_")) {
            setExpandedMacroStep(nextIdx);
        }
    };

    let detail = null;
    if (slot.kind === "barrel") {
        detail = <span className={styles.rowDesc}>{t("barrelDesc")}</span>;
    } else if (slot.kind === "eraser_toggle") {
        detail = <span className={styles.rowDesc}>{t("eraserDesc")}</span>;
    } else if (slot.kind === "mouse") {
        detail = (
            <>
                <Dropdown
                    aria-label={t("kindMouse")}
                    className={styles.dropdownCompact}
                    value={mouseLabel}
                    selectedOptions={[slot.mouse]}
                    onOptionSelect={(_, d) => onChange({ ...slot, mouse: d.optionValue })}
                >
                    {mouseButtons.map(([b, l]) => (
                        <Option key={b} value={b}>{l}</Option>
                    ))}
                </Dropdown>
                <Segmented
                    label={t("triggerMode")}
                    value={slot.mode ?? "hold"}
                    options={[
                        { value: "tap", label: t("modeTap") },
                        { value: "hold", label: t("modeHold") },
                    ]}
                    onChange={(v) => onChange({ ...slot, mode: v })}
                    compact
                    styles={styles}
                />
            </>
        );
    } else if (slot.kind === "shortcut") {
        const keys = slot.keys ?? [];
        const display = keys.join("+");
        detail = (
            <>
                <button
                    type="button"
                    aria-expanded={shortcutExpanded}
                    className={mergeClasses(
                        styles.keyCapture,
                        shortcutExpanded && styles.keyCaptureActive,
                        !display && !shortcutExpanded && styles.keyCaptureEmpty,
                    )}
                    onClick={() => setShortcutExpanded((v) => !v)}
                >
                    {display || t("setKey")}
                </button>
                {keys.length > 0 && (
                    <button
                        type="button"
                        className={styles.modBtn}
                        aria-label={t("clear")}
                        title={t("clear")}
                        onClick={() => onChange({ ...slot, keys: [] })}
                    >
                        ✕
                    </button>
                )}
                <Segmented
                    label={t("triggerMode")}
                    value={slot.mode ?? "hold"}
                    options={[
                        { value: "tap", label: t("modeTap") },
                        { value: "hold", label: t("modeHold") },
                    ]}
                    onChange={(v) => onChange({ ...slot, mode: v })}
                    compact
                    styles={styles}
                />
                <button
                    type="button"
                    className={styles.modBtn}
                    onClick={() => setShortcutExpanded((v) => !v)}
                >
                    {shortcutExpanded ? t("shortcutHide") : t("shortcutEdit")}
                </button>
            </>
        );
    } else if (slot.kind === "macro") {
        detail = (
            <>
                <span className={styles.macroBadge}>
                    {t("macroStepsCount", { count: steps.length })}
                </span>
                <button
                    type="button"
                    className={styles.modBtn}
                    onClick={() => setMacroExpanded((v) => !v)}
                >
                    {macroExpanded ? t("macroHide") : t("macroEdit")}
                </button>
            </>
        );
    }

    return (
        <div className={styles.bindingBlock}>
            <div className={styles.bindingMainRow}>
                <div className={styles.bindingLabel}>{label}</div>
                <div className={styles.bindingControls}>
                    <Dropdown
                        aria-label={label}
                        className={styles.dropdown}
                        value={kindLabel}
                        selectedOptions={[slot.kind]}
                        onOptionSelect={(_, d) => {
                            const nextKind = d.optionValue;
                            if (nextKind === "macro") setMacroExpanded(true);
                            if (nextKind === "shortcut") setShortcutExpanded(true);
                            onChange({ ...slot, kind: nextKind });
                        }}
                    >
                        {kinds.map(([k, l]) => (
                            <Option key={k} value={k}>{l}</Option>
                        ))}
                    </Dropdown>
                    {detail}
                </div>
            </div>
            {slot.kind === "shortcut" && shortcutExpanded && (
                <ShortcutEditorPanel
                    mode="chord"
                    keys={slot.keys ?? []}
                    onChange={(nextKeys) => onChange({ ...slot, keys: nextKeys })}
                    t={t}
                    styles={styles}
                />
            )}
            {slot.kind === "macro" && macroExpanded && (
                <div className={styles.macroPanel}>
                    {steps.length === 0 ? (
                        <div className={styles.rowDesc}>{t("macroEmpty")}</div>
                    ) : (
                        steps.map((step, idx) => {
                            const opLabel = (macroOps.find(([op]) => op === step.op) ?? macroOps[0])[1];
                            const isMouse = step.op.startsWith("mouse_");
                            const isDelay = step.op === "delay_ms";
                            const stepMouseLabel = (mouseButtons.find(([b]) => b === step.button) ?? mouseButtons[0])[1];
                            const stepPickerOpen = !isDelay && !isMouse && expandedMacroStep === idx;
                            return (
                                <React.Fragment key={idx}>
                                    <div className={styles.macroStepRow}>
                                        <span className={styles.macroStepIdx}>{idx + 1}.</span>
                                        <Dropdown
                                            aria-label={`${label} #${idx + 1}`}
                                            className={styles.dropdownCompact}
                                            value={opLabel}
                                            selectedOptions={[step.op]}
                                            onOptionSelect={(_, d) => changeStepOp(idx, d.optionValue)}
                                        >
                                            {macroOps.map(([op, l]) => (
                                                <Option key={op} value={op}>{l}</Option>
                                            ))}
                                        </Dropdown>
                                        {isDelay ? (
                                            <SpinButton
                                                aria-label={t("macroStepDelay")}
                                                className={styles.spin}
                                                value={step.ms ?? 50}
                                                min={0}
                                                max={5000}
                                                step={10}
                                                onChange={(_, d) => {
                                                    const v = numericSpinValue(d);
                                                    if (v !== null) {
                                                        updateStep(idx, { ms: Math.max(0, Math.min(5000, v)) });
                                                    }
                                                }}
                                            />
                                        ) : isMouse ? (
                                            <Dropdown
                                                aria-label={t("kindMouse")}
                                                className={styles.dropdownCompact}
                                                value={stepMouseLabel}
                                                selectedOptions={[step.button ?? "left"]}
                                                onOptionSelect={(_, d) => updateStep(idx, { button: d.optionValue })}
                                            >
                                                {mouseButtons.map(([b, l]) => (
                                                    <Option key={b} value={b}>{l}</Option>
                                                ))}
                                            </Dropdown>
                                        ) : (
                                            <button
                                                type="button"
                                                aria-expanded={stepPickerOpen}
                                                className={mergeClasses(
                                                    styles.keyCapture,
                                                    stepPickerOpen && styles.keyCaptureActive,
                                                    !step.key && !stepPickerOpen && styles.keyCaptureEmpty,
                                                )}
                                                onClick={() =>
                                                    setExpandedMacroStep((prev) => (prev === idx ? null : idx))
                                                }
                                            >
                                                {step.key || t("setStepKey")}
                                            </button>
                                        )}
                                        <div className={styles.macroStepActions}>
                                            <button
                                                type="button"
                                                className={styles.iconBtn}
                                                disabled={idx === 0}
                                                onClick={() => moveStep(idx, -1)}
                                                aria-label="↑"
                                            >
                                                ↑
                                            </button>
                                            <button
                                                type="button"
                                                className={styles.iconBtn}
                                                disabled={idx === steps.length - 1}
                                                onClick={() => moveStep(idx, 1)}
                                                aria-label="↓"
                                            >
                                                ↓
                                            </button>
                                            <button
                                                type="button"
                                                className={styles.iconBtn}
                                                onClick={() => removeStep(idx)}
                                                aria-label={t("clear")}
                                                title={t("clear")}
                                            >
                                                ✕
                                            </button>
                                        </div>
                                    </div>
                                    {stepPickerOpen && (
                                        <ShortcutEditorPanel
                                            mode="single"
                                            value={step.key ?? ""}
                                            nested
                                            onChange={(nextKey) => {
                                                updateStep(idx, { key: nextKey });
                                                setExpandedMacroStep(null);
                                            }}
                                            t={t}
                                            styles={styles}
                                        />
                                    )}
                                </React.Fragment>
                            );
                        })
                    )}
                    <div className={styles.macroAddBar}>
                        <button
                            type="button"
                            className={styles.modBtn}
                            disabled={steps.length >= MAX_MACRO_STEPS}
                            onClick={() => addStep({ op: "key_tap", key: "" })}
                        >
                            {t("macroAddKey")}
                        </button>
                        <button
                            type="button"
                            className={styles.modBtn}
                            disabled={steps.length >= MAX_MACRO_STEPS}
                            onClick={() => addStep({ op: "mouse_tap", button: "left" })}
                        >
                            {t("macroAddMouse")}
                        </button>
                        <button
                            type="button"
                            className={styles.modBtn}
                            disabled={steps.length >= MAX_MACRO_STEPS}
                            onClick={() => addStep({ op: "delay_ms", ms: 50 })}
                        >
                            {t("macroAddDelay")}
                        </button>
                    </div>
                </div>
            )}
        </div>
    );
}

function PenPage({ ctx }) {
    const {
        t,
        styles,
        slots,
        setSlots,
        settings,
        setSettings,
        draftCurve,
        setDraftCurve,
        previewPressureCurve,
        previewTiltSensitivity,
    } = ctx;
    const labels = [t("button1"), t("button2"), t("button3")];
    const savedCurve = normalizeCurve(settings.pressure_curve);
    const curve = normalizeCurve(draftCurve);
    const isCurveDirty = !curvesEqual(curve, savedCurve);
    const presetKey = curvePresetKey(curve);
    const presetOptions = [
        ...CURVE_PRESETS.map((p) => ({ key: p.key, label: t(p.labelKey) })),
        { key: "custom", label: t("curveCustom") },
    ];
    const presetLabel = (presetOptions.find((p) => p.key === presetKey) ?? presetOptions[presetOptions.length - 1]).label;

    const rawTilt = typeof settings.tilt_sensitivity === "number" && Number.isFinite(settings.tilt_sensitivity)
        ? settings.tilt_sensitivity
        : 1.0;
    const tilt = Math.min(2.5, Math.max(0, rawTilt));

    const applyTilt = (next) => {
        previewTiltSensitivity(next);
        setSettings((prev) => ({ ...prev, tilt_sensitivity: next }));
    };

    const previewAndSetDraft = (next) => {
        previewPressureCurve(next);
        setDraftCurve(next);
    };

    const onApplyCurve = () => {
        const next = normalizeCurve(draftCurve);
        previewPressureCurve(next);
        setDraftCurve(next);
        setSettings((prev) => ({ ...prev, pressure_curve: next }));
    };

    const onRevertCurve = () => {
        previewAndSetDraft(savedCurve);
    };

    const onSelectPreset = (key) => {
        const preset = CURVE_PRESETS.find((p) => p.key === key);
        if (!preset) return;
        previewAndSetDraft({
            ...DEFAULT_PRESSURE_CURVE,
            x1: preset.x1,
            y1: preset.y1,
            x2: preset.x2,
            y2: preset.y2,
        });
    };

    return (
        <>
            <h1 className={styles.pageTitle}>{t("navPen")}</h1>
            <p className={styles.intro}>{t("penIntro")}</p>
            <section className={styles.card}>
                {labels.map((label, idx) => (
                    <BindingRow
                        key={idx}
                        label={label}
                        slot={slots[idx]}
                        onChange={(next) => {
                            const ns = [...slots];
                            ns[idx] = next;
                            setSlots(ns);
                        }}
                        t={t}
                        styles={styles}
                    />
                ))}
            </section>
            <section className={styles.card}>
                <Row title={t("pressureCurve")} desc={t("pressureCurveDesc")} styles={styles}>
                    <Dropdown
                        aria-label={t("pressureCurve")}
                        className={styles.dropdown}
                        value={presetLabel}
                        selectedOptions={[presetKey]}
                        onOptionSelect={(_, d) => onSelectPreset(d.optionValue)}
                    >
                        {CURVE_PRESETS.map((p) => (
                            <Option key={p.key} value={p.key}>{t(p.labelKey)}</Option>
                        ))}
                        {presetKey === "custom" && (
                            <Option value="custom">{t("curveCustom")}</Option>
                        )}
                    </Dropdown>
                    <Button onClick={() => previewAndSetDraft({ ...DEFAULT_PRESSURE_CURVE })}>
                        {t("resetCurve")}
                    </Button>
                </Row>
                <div style={{ borderBottom: `1px solid ${tokens.colorNeutralStroke2}` }}>
                    <PressureCurveEditor
                        curve={curve}
                        onPreview={previewPressureCurve}
                        onChange={setDraftCurve}
                        t={t}
                    />
                    <div
                        style={{
                            display: "flex",
                            justifyContent: "flex-end",
                            gap: "8px",
                            padding: "0 0 14px",
                        }}
                    >
                        <Button
                            disabled={!isCurveDirty}
                            onClick={onRevertCurve}
                        >
                            {t("revertCurve")}
                        </Button>
                        <Button
                            appearance={isCurveDirty ? "primary" : "secondary"}
                            disabled={!isCurveDirty}
                            onClick={onApplyCurve}
                        >
                            {t("applyCurve")}
                        </Button>
                    </div>
                </div>
                <Row title={t("tiltSensitivity")} desc={t("tiltSensitivityDesc")} styles={styles}>
                    <Slider
                        aria-label={t("tiltSensitivity")}
                        className={styles.slider}
                        min={0}
                        max={250}
                        step={5}
                        value={Math.round(tilt * 100)}
                        onChange={(_, d) => applyTilt(Number((d.value / 100).toFixed(2)))}
                    />
                    <span className={styles.sliderValue}>{tilt.toFixed(2)}×</span>
                    <Button onClick={() => applyTilt(1.0)}>{t("resetTilt")}</Button>
                </Row>
            </section>
            <div className={styles.footer}>
                <span>{t("applyImmediate")}</span>
            </div>
        </>
    );
}

function SystemPage({ ctx }) {
    const { t, styles, settings, setSettings, elevated } = ctx;
    const languages = [
        ["system", t("languageSystem")],
        ["en", "English"],
        ["zh", "简体中文"],
    ];
    const language = settings.language ?? "system";
    return (
        <>
            <h1 className={styles.pageTitle}>{t("navSystem")}</h1>
            <section className={styles.card}>
                <SwitchRow
                    title={t("autostart")}
                    checked={settings.autostart}
                    onChange={(v) => setSettings({ ...settings, autostart: v })}
                    styles={styles}
                />
                <SwitchRow
                    title={t("runAsAdmin")}
                    desc={t("runAsAdminDesc", { now: elevated ? t("elevatedNow") : t("unelevatedNow") })}
                    checked={settings.run_as_admin}
                    onChange={(v) => setSettings({ ...settings, run_as_admin: v })}
                    styles={styles}
                />
                <SwitchRow
                    title={t("hud")}
                    desc={t("hudDesc")}
                    checked={settings.hud_enabled !== false}
                    onChange={(v) => setSettings({ ...settings, hud_enabled: v })}
                    styles={styles}
                />
                <Row title={t("language")} styles={styles}>
                    <Dropdown
                        aria-label={t("language")}
                        className={styles.dropdown}
                        value={(languages.find(([k]) => k === language) ?? languages[0])[1]}
                        selectedOptions={[language]}
                        onOptionSelect={(_, d) => setSettings({ ...settings, language: d.optionValue })}
                    >
                        {languages.map(([k, l]) => (
                            <Option key={k} value={k}>{l}</Option>
                        ))}
                    </Dropdown>
                </Row>
            </section>
            <section className={mergeClasses(styles.card, styles.about)}>
                <div style={{ flex: 1 }}>
                    <div>Penflow {pkg.version}</div>
                    <div className={styles.rowDesc}>{t("aboutDesc")}</div>
                </div>
                <Button onClick={() => invoke("open_log_folder").catch(() => {})}>{t("openLogs")}</Button>
            </section>
        </>
    );
}

// ---------- app ----------

const PAGES = [
    { id: "home", label: "navHome", Icon: TabletIcon, Page: HomePage },
    { id: "display", label: "navDisplay", Icon: MonitorIcon, Page: DisplayPage },
    { id: "pen", label: "navPen", Icon: PenIcon, Page: PenPage },
    { id: "system", label: "navSystem", Icon: SlidersIcon, Page: SystemPage },
];

export default function App() {
    const styles = useStyles();
    const [page, setPage] = useState("home");
    const [status, setStatus] = useState({ state: "stopped" });
    // The most recent error, kept after the service moves on to retrying
    // ("Preparing", "Waiting for tablet") so it can still be read. Cleared
    // once a session connects or the service is paused.
    const [lastError, setLastError] = useState("");
    const [settings, setSettings] = useState(null);
    const [systemChinese, setSystemChinese] = useState(
        () => (navigator.language || "").toLowerCase().startsWith("zh"),
    );
    const [slots, setSlots] = useState([
        { kind: "shortcut", keys: ["Ctrl"], mode: "hold", mouse: "left", steps: [] },
        { kind: "shortcut", keys: ["Shift"], mode: "hold", mouse: "left", steps: [] },
        { kind: "shortcut", keys: ["E"], mode: "tap", mouse: "left", steps: [] },
    ]);
    const [draftCurve, setDraftCurve] = useState(() => ({ ...DEFAULT_PRESSURE_CURVE }));
    const [saveMsg, setSaveMsg] = useState(null);
    const [elevated, setElevated] = useState(false);
    const [vddInstalled, setVddInstalled] = useState(true);
    const [vddInstalling, setVddInstalling] = useState(false);
    const [vddInstallError, setVddInstallError] = useState("");
    const [vmultiInstalled, setVmultiInstalled] = useState(true);
    const [vmultiInstalling, setVmultiInstalling] = useState(false);
    const [vmultiInstallError, setVmultiInstallError] = useState("");
    // Hardware ID of another tablet driver's VMulti (Huion / Gaomon) when
    // it sits where Penflow's should be; "" when there is none.
    const [vmultiOther, setVmultiOther] = useState("");
    // Skip the first auto-save pass so loading settings from disk doesn't
    // immediately round-trip them back.
    const skipNextAutoSaveRef = useRef(true);
    // The last persisted run_as_admin, so the UAC relaunch only happens on
    // the off→on transition.
    const prevRunAsAdminRef = useRef(false);

    const lang = resolveLanguage(settings?.language ?? "system", systemChinese);
    const t = useMemo(() => translator(lang), [lang]);
    useEffect(() => {
        document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    }, [lang]);

    useEffect(() => {
        (async () => {
            try { setSystemChinese(await invoke("system_language_is_chinese")); } catch {}
            const s = await invoke("get_settings");
            prevRunAsAdminRef.current = !!s.run_as_admin;
            setSettings(s);
            setSlots([
                bindingToState(s.bindings.button_0),
                bindingToState(s.bindings.button_1),
                bindingToState(s.bindings.button_2),
            ]);
            setDraftCurve(normalizeCurve(s.pressure_curve));
            try { setElevated(await invoke("is_elevated")); } catch {}
            try { setStatus(await invoke("get_status")); } catch {}
            try { setVddInstalled(await invoke("is_vdd_installed")); } catch {}
            try { setVmultiInstalled(await invoke("is_vmulti_installed")); } catch {}
            try { setVmultiOther((await invoke("vmulti_other_driver")) ?? ""); } catch {}
        })();
        const unlistenP = listen("service-state", (ev) => setStatus(ev.payload));
        return () => { unlistenP.then((fn) => fn()).catch(() => {}); };
    }, []);

    useEffect(() => {
        if (status.state === "error") setLastError(status.message);
        else if (status.state === "connected" || status.state === "stopped") setLastError("");
    }, [status]);

    const installDriver = useCallback(async (command, check, setBusy, setErr, setOk) => {
        setBusy(true);
        setErr("");
        try {
            await invoke(command);
            setOk(await invoke(check));
        } catch (e) {
            setErr(String(e));
        } finally {
            setBusy(false);
        }
    }, []);

    // Persist the settings and button bindings. Used by the debounced
    // auto-save and by Reconnect, which flushes pending changes first.
    const persistSettings = useCallback(async () => {
        if (!settings) return;
        const next = {
            ...settings,
            bindings: {
                button_0: stateToBinding(slots[0]),
                button_1: stateToBinding(slots[1]),
                button_2: stateToBinding(slots[2]),
            },
        };
        setSaveMsg({ key: "saving" });
        try {
            await invoke("save_settings", { new: next });
            if (!curvesEqual(draftCurve, normalizeCurve(next.pressure_curve))) {
                invoke("preview_pressure_curve", { curve: draftCurve }).catch(() => {});
            }
            setSaveMsg({ key: "saved" });
            const wasOn = prevRunAsAdminRef.current;
            prevRunAsAdminRef.current = !!next.run_as_admin;
            if (next.run_as_admin && !wasOn && !(await invoke("is_elevated"))) {
                setSaveMsg({ key: "relaunching" });
                await invoke("relaunch_as_admin");
            }
        } catch (e) {
            setSaveMsg({ key: "saveFailed", error: String(e) });
        }
    }, [settings, slots, draftCurve]);

    useEffect(() => {
        if (!settings) return;
        if (skipNextAutoSaveRef.current) {
            skipNextAutoSaveRef.current = false;
            return;
        }
        const timer = setTimeout(persistSettings, 400);
        return () => clearTimeout(timer);
    }, [persistSettings, settings]);

    useEffect(() => {
        if (saveMsg?.key === "saved" || saveMsg?.key === "saveFailed") {
            const timer = setTimeout(() => setSaveMsg(null), 3000);
            return () => clearTimeout(timer);
        }
    }, [saveMsg]);

    // Pause / Resume. Resume flushes a pending save first so a setting
    // changed in the last 400 ms reaches the new session.
    const onToggle = useCallback(async () => {
        const cur = await invoke("get_status");
        if (cur.state === "stopped") {
            await persistSettings();
            await invoke("start_service");
        } else {
            await invoke("stop_service");
        }
    }, [persistSettings]);

    // Save, then restart the service so the settings apply now.
    const onConnect = useCallback(async () => {
        await persistSettings();
        const cur = await invoke("get_status");
        if (cur.state !== "stopped") await invoke("stop_service");
        await invoke("start_service");
    }, [persistSettings]);

    // Live-push pressure curve edits to any running session without waiting
    // for the 400 ms debounced disk save.
    const previewPressureCurve = useCallback((curve) => {
        invoke("preview_pressure_curve", { curve }).catch(() => {});
    }, []);

    // Live-push tilt sensitivity edits to any running session without waiting
    // for the 400 ms debounced disk save.
    const previewTiltSensitivity = useCallback((tiltSensitivity) => {
        invoke("preview_tilt_sensitivity", { tiltSensitivity }).catch(() => {});
    }, []);

    if (!settings) {
        return (
            <div style={{ padding: 28 }}>
                <Text>{t("loading")}</Text>
            </div>
        );
    }

    const ph = phase(status);
    const shortState = {
        connected: t("stateConnected"),
        waiting: t("stateWaiting"),
        preparing: t("statePreparing"),
        connecting: t("stateConnecting"),
        stopped: t("stateStopped"),
        error: t("stateError"),
    }[ph];

    const Banners = () => (
        <>
            {!vddInstalled && (
                <MessageBar intent={vddInstallError ? "error" : "warning"}>
                    <MessageBarBody>
                        <MessageBarTitle>{vddInstallError ? t("vddFailed") : t("vddMissing")}</MessageBarTitle>
                        <span className={styles.wrap}>{vddInstallError || t("vddMissingBody")}</span>
                    </MessageBarBody>
                    <MessageBarActions>
                        {vddInstalling ? (
                            <Spinner size="tiny" label={t("installing")} />
                        ) : (
                            <Button
                                appearance="primary"
                                onClick={() =>
                                    installDriver("install_vdd", "is_vdd_installed",
                                        setVddInstalling, setVddInstallError, setVddInstalled)}
                            >
                                {t("install")}
                            </Button>
                        )}
                    </MessageBarActions>
                </MessageBar>
            )}
            {!vmultiInstalled && (
                <MessageBar intent={vmultiInstallError ? "error" : "warning"}>
                    <MessageBarBody>
                        <MessageBarTitle>
                            {vmultiInstallError ? t("penFailed") : vmultiOther ? t("penOther") : t("penMissing")}
                        </MessageBarTitle>
                        <span className={styles.wrap}>
                            {vmultiInstallError
                                || (vmultiOther ? t("penOtherBody", { id: vmultiOther }) : t("penMissingBody"))}
                        </span>
                    </MessageBarBody>
                    <MessageBarActions>
                        {vmultiInstalling ? (
                            <Spinner size="tiny" label={t("installing")} />
                        ) : (
                            <Button
                                appearance="primary"
                                onClick={() =>
                                    installDriver("install_vmulti", "is_vmulti_installed",
                                        setVmultiInstalling, setVmultiInstallError, setVmultiInstalled)}
                            >
                                {t("install")}
                            </Button>
                        )}
                    </MessageBarActions>
                </MessageBar>
            )}
        </>
    );

    const Footer = () => (
        <div className={styles.footer}>
            {vddInstalled && (
                <span className={styles.footerItem}><CheckIcon />{t("vddOk")}</span>
            )}
            {vmultiInstalled && (
                <span className={styles.footerItem}><CheckIcon />{t("penOk")}</span>
            )}
            <span className={styles.footerEnd}>
                {saveMsg ? t(saveMsg.key, { error: saveMsg.error }) : t("autosave")}
            </span>
        </div>
    );

    const ctx = {
        t, styles, status, settings, setSettings, slots, setSlots,
        draftCurve, setDraftCurve, lastError,
        elevated, onToggle, onConnect, previewPressureCurve, previewTiltSensitivity,
        Banners, Footer,
    };
    const current = PAGES.find((p) => p.id === page) ?? PAGES[0];

    return (
        <div className={styles.shell}>
            <nav className={styles.rail} aria-label="Penflow">
                {PAGES.map(({ id, label, Icon }) => (
                    <button
                        key={id}
                        type="button"
                        aria-current={page === id ? "page" : undefined}
                        className={mergeClasses(styles.navItem, page === id && styles.navItemOn)}
                        onClick={() => setPage(id)}
                    >
                        <Icon />
                        {t(label)}
                    </button>
                ))}
                <div className={styles.railStatus} title={shortState}>
                    <span className={styles.dot} style={{ backgroundColor: PHASE_COLOR[ph] }} />
                    {shortState}
                </div>
            </nav>
            <main className={styles.main}>
                <current.Page ctx={ctx} />
            </main>
        </div>
    );
}
