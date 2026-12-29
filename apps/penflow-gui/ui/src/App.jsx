import React, { useEffect, useState, useCallback, useRef, useMemo } from "react";
import {
    Button,
    Input,
    Switch,
    Dropdown,
    Combobox,
    Option,
    OptionGroup,
    SpinButton,
    Slider,
    Text,
    Dialog,
    DialogSurface,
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

const CARD_BG = "var(--pf-card-bg)";

const useStyles = makeStyles({
    shell: {
        display: "grid",
        gridTemplateColumns: "200px minmax(0, 1fr)",
        height: "100vh",
        backgroundColor: "var(--pf-window-bg)",
        color: tokens.colorNeutralForeground1,
    },
    rail: {
        display: "flex",
        flexDirection: "column",
        gap: "2px",
        ...shorthands.padding("24px", "8px", "24px"),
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
        ":hover": { backgroundColor: "var(--pf-hover-bg)" },
    },
    navItemOn: {
        backgroundColor: "var(--pf-active-bg)",
        color: tokens.colorNeutralForeground1,
        "::before": {
            content: '""',
            position: "absolute",
            left: "0",
            top: "50%",
            transform: "translateY(-50%)",
            width: "3px",
            height: "16px",
            ...shorthands.borderRadius("2px"),
            backgroundColor: tokens.colorBrandForeground1,
        },
    },
    railFooter: {
        marginTop: "auto",
        display: "flex",
        flexDirection: "column",
        gap: "6px",
        ...shorthands.padding("0", "12px"),
    },
    railStatusRow: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        minHeight: "20px",
        color: tokens.colorNeutralForeground2,
        fontSize: "13px",
        lineHeight: "18px",
    },
    railStatusIcon: {
        width: "14px",
        height: "14px",
        flexShrink: 0,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
    },
    railStatusText: {
        minWidth: 0,
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
    },
    dot: {
        width: "8px",
        height: "8px",
        ...shorthands.borderRadius("50%"),
        flexShrink: 0,
    },
    mainWrap: {
        position: "relative",
        minWidth: 0,
        minHeight: 0,
        height: "100%",
        overflow: "hidden",
    },
    main: {
        height: "100%",
        boxSizing: "border-box",
        overflowY: "auto",
        ...shorthands.padding("24px", "28px"),
        display: "flex",
        flexDirection: "column",
        gap: "14px",
    },
    mainWithDirtyBar: {
        paddingBottom: "88px",
    },
    dirtyBar: {
        position: "absolute",
        right: "28px",
        bottom: "24px",
        zIndex: 20,
        maxWidth: "calc(100% - 56px)",
        display: "flex",
        alignItems: "center",
        gap: "12px",
        ...shorthands.padding("10px", "12px", "10px", "16px"),
        backgroundColor: "var(--pf-infobar-bg)",
        ...shorthands.border("1px", "solid", "var(--pf-infobar-border)"),
        ...shorthands.borderRadius("8px"),
        color: tokens.colorNeutralForeground1,
    },
    dirtyBarIcon: {
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        width: "16px",
        height: "16px",
        flexShrink: 0,
        ...shorthands.borderRadius("50%"),
        backgroundColor: tokens.colorBrandBackground,
        color: tokens.colorNeutralForegroundOnBrand,
    },
    dirtyBarText: {
        fontSize: "13px",
        lineHeight: "18px",
        color: tokens.colorNeutralForeground1,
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
        marginTop: "3px",
        color: tokens.colorNeutralForeground2,
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
    },
    pauseBtn: {
        backgroundColor: "var(--pf-pause-bg)",
        color: "var(--pf-pause-fg)",
        ...shorthands.borderColor("var(--pf-pause-bg)"),
        ":hover": {
            backgroundColor: "var(--pf-pause-bg-hover)",
            color: "var(--pf-pause-fg)",
            ...shorthands.borderColor("var(--pf-pause-bg-hover)"),
        },
        ":hover:active": {
            backgroundColor: "var(--pf-pause-bg-active)",
            color: "var(--pf-pause-fg)",
            ...shorthands.borderColor("var(--pf-pause-bg-active)"),
        },
    },
    tiles: {
        display: "grid",
        gridTemplateColumns: "repeat(3, minmax(0, 1fr))",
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
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
    },
    rowControl: {
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexShrink: 0,
    },
    inlineDesc: {
        marginLeft: "4px",
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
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
        ":hover": { backgroundColor: "var(--pf-card-hover-bg)" },
        ":not(:first-child)": { ...shorthands.borderLeft("1px", "solid", tokens.colorNeutralStroke1) },
    },
    segBtnCompact: {
        minWidth: "48px",
        height: "28px",
        ...shorthands.padding("0", "10px"),
        fontSize: "12px",
    },
    segBtnOn: {
        backgroundColor: "var(--pf-seg-on-bg)",
        color: tokens.colorBrandForeground2,
        ":hover": { backgroundColor: "var(--pf-seg-on-hover-bg)" },
    },
    dropdown: { minWidth: "160px" },
    dropdownCompact: { minWidth: "136px" },
    resDropdown: { minWidth: "200px" },
    spin: { width: "96px" },
    times: { color: tokens.colorNeutralForeground3 },
    slider: { width: "200px" },
    sliderWrap: {
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        width: "200px",
    },
    sliderCenterNotch: {
        position: "absolute",
        left: "50%",
        top: "50%",
        transform: "translate(-50%, -50%)",
        width: "2px",
        height: "12px",
        ...shorthands.borderRadius("1px"),
        backgroundColor: tokens.colorNeutralStroke1,
        pointerEvents: "none",
    },
    sliderValue: {
        width: "48px",
        textAlign: "right",
        paddingRight: "12px",
    },
    sliderCombo: {
        width: "88px",
        minWidth: "0",
    },
    sliderComboInput: {
        width: "100%",
        minWidth: "0",
        textAlign: "left",
    },
    sliderComboListbox: {
        minWidth: "88px",
        width: "max-content",
        boxSizing: "border-box",
        maxHeight: "200px",
        overflowY: "auto",
    },
    sliderUnit: {
        width: "36px",
        flexShrink: 0,
        fontSize: "12px",
        textAlign: "right",
        color: tokens.colorNeutralForeground3,
        paddingBottom: "2px",
    },
    footer: {
        marginTop: "auto",
        display: "flex",
        alignItems: "center",
        gap: "18px",
        flexWrap: "wrap",
        color: tokens.colorNeutralForeground2,
        fontSize: "13px",
    },
    footerEnd: { marginLeft: "auto" },
    pageHeader: {
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "12px",
        height: "30px",
        margin: "0 0 2px",
    },
    pageTitle: {
        margin: "0",
        fontSize: "22px",
        lineHeight: "30px",
        fontWeight: 600,
    },
    saveStatus: {
        display: "inline-flex",
        alignItems: "center",
        gap: "6px",
        fontSize: "12px",
        lineHeight: "16px",
        color: tokens.colorNeutralForeground3,
        whiteSpace: "nowrap",
        flexShrink: 0,
        paddingRight: "6px",
    },
    saveAlertBar: {
        display: "flex",
        alignItems: "center",
        gap: "12px",
        ...shorthands.padding("10px", "12px", "10px", "16px"),
        ...shorthands.borderRadius("8px"),
        fontSize: "13px",
        lineHeight: "18px",
    },
    saveAlertError: {
        backgroundColor: "var(--pf-hero-err-bg)",
        ...shorthands.border("1px", "solid", "var(--pf-hero-err-fg)"),
        color: tokens.colorNeutralForeground1,
    },
    saveAlertInfo: {
        backgroundColor: "var(--pf-infobar-bg)",
        ...shorthands.border("1px", "solid", "var(--pf-infobar-border)"),
        color: tokens.colorNeutralForeground1,
    },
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
        ":hover": { backgroundColor: "var(--pf-card-hover-bg)" },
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
        ":hover": { backgroundColor: "var(--pf-card-hover-bg)" },
        ":disabled": { opacity: 0.35, cursor: "default" },
    },
    keyCaptureActive: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
        ":hover": {
            ...shorthands.borderColor(tokens.colorBrandStroke1),
            backgroundColor: tokens.colorBrandBackground2Hover,
        },
    },
    shortcutInlineWrap: {
        display: "inline-flex",
        alignItems: "center",
        gap: "4px",
        flexWrap: "wrap",
        minWidth: 0,
    },
    shortcutTriggerBtn: {
        display: "inline-flex",
        alignItems: "center",
        flexWrap: "wrap",
        gap: "4px",
        minHeight: "32px",
        minWidth: "136px",
        maxWidth: "270px",
        ...shorthands.padding("3px", "10px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        borderBottomColor: tokens.colorNeutralStrokeAccessible,
        ...shorthands.borderRadius("4px"),
        backgroundColor: tokens.colorNeutralBackground1,
        color: tokens.colorNeutralForeground1,
        fontFamily: "inherit",
        fontSize: "13px",
        textAlign: "left",
        cursor: "pointer",
        ":hover": {
            backgroundColor: tokens.colorNeutralBackground1Hover,
            ...shorthands.borderColor(tokens.colorNeutralStroke1Hover),
            borderBottomColor: tokens.colorNeutralStrokeAccessibleHover,
        },
        ":active": {
            backgroundColor: tokens.colorNeutralBackground1Pressed,
        },
    },
    shortcutPlaceholder: {
        fontSize: "13px",
        color: tokens.colorNeutralForeground3,
    },
    overlayBackdrop: {
        backgroundColor: "var(--pf-backdrop-bg)",
    },
    overlaySurface: {
        width: "min(560px, calc(100vw - 32px))",
        maxWidth: "calc(100vw - 32px)",
        height: "fit-content",
        maxHeight: "calc(100vh - 32px)",
        display: "flex",
        flexDirection: "column",
        boxSizing: "border-box",
        overflow: "hidden",
        ...shorthands.padding("0"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        ...shorthands.borderRadius("8px"),
        backgroundColor: "var(--pf-dialog-bg)",
        color: tokens.colorNeutralForeground1,
    },
    overlayHeader: {
        flexShrink: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        flexWrap: "wrap",
        gap: "8px",
        minHeight: "48px",
        ...shorthands.padding("10px", "12px", "10px", "16px"),
        ...shorthands.borderBottom("1px", "solid", tokens.colorNeutralStroke2),
    },
    overlayHeaderSummary: {
        display: "flex",
        alignItems: "center",
        flexWrap: "wrap",
        gap: "5px",
        flex: "1 1 160px",
        minWidth: 0,
    },
    overlayBody: {
        display: "flex",
        flexDirection: "column",
        flex: "1 1 auto",
        minHeight: 0,
        overflowY: "auto",
        ...shorthands.padding("0", "16px", "14px"),
    },
    overlayRow: {
        flexShrink: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        flexWrap: "wrap",
        gap: "12px",
        minHeight: "48px",
        ...shorthands.padding("10px", "0", "0"),
        ...shorthands.borderTop("1px", "solid", tokens.colorNeutralStroke2),
    },
    overlayRowStack: {
        display: "flex",
        flexDirection: "column",
        flex: "1 1 auto",
        minHeight: 0,
        gap: "10px",
        ...shorthands.padding("12px", "0"),
    },
    keycap: {
        display: "inline-flex",
        alignItems: "center",
        gap: "4px",
        ...shorthands.padding("2px", "7px"),
        ...shorthands.borderRadius("4px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        backgroundColor: "var(--pf-dialog-hover-bg)",
        color: tokens.colorNeutralForeground1,
        fontFamily: "inherit",
        fontSize: "12px",
        lineHeight: "18px",
    },
    keycapBtn: {
        cursor: "pointer",
        ":hover": {
            backgroundColor: "var(--pf-strong-hover-bg)",
            ...shorthands.borderColor(tokens.colorNeutralStroke1Hover),
        },
    },
    keycapLive: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
    },
    keycapRemove: {
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        ...shorthands.border("0"),
        ...shorthands.padding("0", "1px"),
        backgroundColor: "transparent",
        color: tokens.colorNeutralForeground2,
        fontFamily: "inherit",
        cursor: "pointer",
        ":hover": { color: tokens.colorNeutralForeground1 },
    },
    modifierRow: {
        display: "grid",
        gridTemplateColumns: "repeat(4, minmax(0, 1fr))",
        gap: "6px",
        flex: "1 1 240px",
        maxWidth: "420px",
    },
    modToggle: {
        height: "30px",
        ...shorthands.padding("0", "8px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke1),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "var(--pf-surface-bg)",
        color: tokens.colorNeutralForeground2,
        fontFamily: "inherit",
        fontSize: "12px",
        cursor: "pointer",
        ":hover": { backgroundColor: "var(--pf-dialog-active-bg)" },
    },
    modToggleOn: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
        ":hover": { backgroundColor: tokens.colorBrandBackground2Hover },
    },
    shortcutFilterRow: {
        flexShrink: 0,
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexWrap: "wrap",
    },
    inlineKeyScroll: {
        flex: "1 1 auto",
        minHeight: "100px",
        maxHeight: "min(258px, 35vh)",
        overflowY: "auto",
        display: "flex",
        flexDirection: "column",
        gap: "12px",
        paddingRight: "4px",
    },
    keyGroupTitle: {
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
        marginBottom: "6px",
    },
    keyGrid: {
        display: "grid",
        gridTemplateColumns: "repeat(auto-fill, minmax(96px, 1fr))",
        gap: "6px",
    },
    keyOptionBtn: {
        display: "flex",
        flexDirection: "column",
        justifyContent: "center",
        minWidth: 0,
        minHeight: "36px",
        ...shorthands.padding("5px", "9px"),
        ...shorthands.borderRadius("4px"),
        ...shorthands.border("1px", "solid", tokens.colorNeutralStroke2),
        backgroundColor: "var(--pf-surface-bg)",
        color: tokens.colorNeutralForeground1,
        fontFamily: "inherit",
        fontSize: "12px",
        cursor: "pointer",
        textAlign: "left",
        ":hover": {
            backgroundColor: "var(--pf-dialog-active-bg)",
            ...shorthands.borderColor(tokens.colorNeutralStroke1),
        },
    },
    keyOptionBtnSelected: {
        ...shorthands.borderColor(tokens.colorBrandStroke1),
        backgroundColor: tokens.colorBrandBackground2,
        color: tokens.colorBrandForeground2,
        ":hover": { backgroundColor: tokens.colorBrandBackground2Hover },
    },
    keyOptionToken: {
        fontFamily: "inherit",
        fontSize: "12px",
        fontWeight: 500,
        lineHeight: "14px",
        whiteSpace: "nowrap",
        overflow: "hidden",
        textOverflow: "ellipsis",
    },
    keyOptionDesc: {
        fontSize: "10px",
        color: tokens.colorNeutralForeground3,
        whiteSpace: "nowrap",
        overflow: "hidden",
        textOverflow: "ellipsis",
    },
    alignEnd: {
        marginLeft: "auto",
        flexShrink: 0,
    },
    macroBadge: {
        fontSize: "12px",
        color: tokens.colorNeutralForeground3,
        ...shorthands.padding("2px", "8px"),
        ...shorthands.borderRadius("4px"),
        backgroundColor: "var(--pf-subtle-bg)",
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
    macroStepRight: {
        marginLeft: "auto",
        display: "flex",
        alignItems: "center",
        gap: "8px",
        flexShrink: 0,
    },
    macroStepActions: {
        display: "flex",
        alignItems: "center",
        gap: "4px",
    },
    macroAddBar: {
        display: "flex",
        alignItems: "center",
        justifyContent: "flex-end",
        gap: "8px",
        flexWrap: "wrap",
        paddingTop: "2px",
    },
    macroHeaderBar: {
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "12px",
        minHeight: "48px",
        ...shorthands.padding("6px", "0"),
        ...shorthands.borderBottom("1px", "solid", tokens.colorNeutralStroke2),
    },
    macroListRow: {
        position: "relative",
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: "12px",
        minHeight: "48px",
        ...shorthands.padding("8px", "10px"),
        margin: "4px -10px",
        ...shorthands.borderRadius("6px"),
        cursor: "pointer",
        ":hover": { backgroundColor: "var(--pf-macro-hover-bg)" },
    },
    macroListRowOn: {
        backgroundColor: "var(--pf-macro-active-bg)",
        ":hover": { backgroundColor: "var(--pf-macro-active-hover-bg)" },
        "::before": {
            content: '""',
            position: "absolute",
            left: "0",
            top: "50%",
            transform: "translateY(-50%)",
            width: "3px",
            height: "24px",
            ...shorthands.borderRadius("2px"),
            backgroundColor: tokens.colorBrandForeground1,
        },
    },
    macroListMain: {
        display: "flex",
        alignItems: "center",
        gap: "10px",
        minWidth: 0,
        flex: 1,
    },
    macroListName: {
        fontWeight: 500,
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
    },
    macroEditorSteps: {
        ...shorthands.padding("12px", "0", "10px"),
        display: "flex",
        flexDirection: "column",
        gap: "8px",
    },
    macroBadgeNew: {
        color: "var(--pf-badge-new-fg)",
        backgroundColor: "var(--pf-badge-new-bg)",
    },
    macroBadgeDirty: {
        color: tokens.colorBrandForeground1,
        backgroundColor: tokens.colorBrandBackground2,
    },
    macroBadgeDelete: {
        color: "var(--pf-badge-del-fg)",
        backgroundColor: "var(--pf-badge-del-bg)",
    },
    macroListRowDeleted: {
        opacity: 0.72,
        cursor: "default",
        ":hover": { backgroundColor: "transparent" },
    },
    macroListNameDeleted: {
        textDecorationLine: "line-through",
        color: tokens.colorNeutralForeground3,
    },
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
const MacroIcon = (p) => (
    <Svg {...p}>
        <path d="M4 6h11M4 12h8M4 18h11" />
        <path d="M16 9l4 3-4 3V9z" />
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
const CheckIcon = ({ size = 14, stroke = "var(--pf-check-fg)", strokeWidth = "2.2" }) => (
    <Svg size={size} strokeWidth={strokeWidth} stroke={stroke}>
        <path d="M5 12l5 5 9-10" />
    </Svg>
);
const DismissIcon = ({ size = 12 }) => (
    <Svg size={size} strokeWidth="2">
        <path d="M6 6l12 12M18 6L6 18" />
    </Svg>
);
const InfoGlyph = () => (
    <svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden="true">
        <circle cx="6" cy="3.1" r="0.95" fill="currentColor" />
        <rect x="5.2" y="5.2" width="1.6" height="4.2" rx="0.8" fill="currentColor" />
    </svg>
);
const SearchIcon = ({ size = 14 }) => (
    <Svg size={size} strokeWidth="1.8">
        <circle cx="11" cy="11" r="6.5" />
        <path d="M16 16l4.5 4.5" />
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

const MIN_VDD_WIDTH = 640;
const MIN_VDD_HEIGHT = 480;
const MAX_VDD_WIDTH = 7680;
const MAX_VDD_HEIGHT = 4320;

const MIN_FPS = 24;
const MAX_FPS = 165;
const FPS_PRESETS = [24, 30, 48, 60, 90, 120, 144, 165];

const MIN_BITRATE_MBPS = 5;
const MAX_BITRATE_MBPS = 100;
const BITRATE_PRESETS = Array.from({ length: 10 }, (_, i) => (i + 1) * 10);

const MODIFIER_TOKENS = MODIFIER_ITEMS.map((m) => m.token);

function topologyOptions(t) {
    return [
        { value: "extend", label: t("extend") },
        { value: "duplicate", label: t("duplicate") },
        { value: "pen_only", label: t("penOnly") },
    ];
}

function mouseButtonOptions(t) {
    return [
        ["left", t("mouseLeft")],
        ["middle", t("mouseMiddle")],
        ["right", t("mouseRight")],
        ["x1", t("mouseX1")],
        ["x2", t("mouseX2")],
    ];
}

function buttonLabels(t) {
    return [t("button1"), t("button2"), t("button3")];
}

function bpsToMbps(bps) {
    return Math.round(bps / 1_000_000);
}

function snapToStep(value, min, max, step = 1) {
    const n = Number(value);
    if (!Number.isFinite(n)) return min;
    const clamped = Math.min(max, Math.max(min, n));
    if (step <= 1) return Math.round(clamped);
    const snapped = min + Math.round((clamped - min) / step) * step;
    return Math.min(max, Math.max(min, snapped));
}

const DEFAULT_DUPLICATE_RESOLUTION = { mode: "match_extend" };
const PRIMARY_MONITOR_SENTINEL = "__primary__";
const RESOLUTION_GROUPS = [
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
const RESOLUTION_PRESETS = RESOLUTION_GROUPS.flatMap((g) => g.presets);

function normalizeDuplicateResolution(raw) {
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

function duplicateResolutionKey(dup) {
    if (dup.mode === "match_extend") return "auto_match_extend";
    if (dup.mode === "native") return "auto_native";
    return resolutionKey(dup);
}

function duplicateResolutionSummary(dup, vddRes, status, t) {
    if (dup.mode === "match_extend") return `${vddRes.width}×${vddRes.height}`;
    if (dup.mode === "native") {
        if (status?.state === "connected" && status.device_width && status.device_height) {
            return `${status.device_width}×${status.device_height}`;
        }
        return t("dupResNativeShort");
    }
    return `${dup.width}×${dup.height}`;
}

function resolutionKey(r, presets = RESOLUTION_PRESETS) {
    const key = `${r.width}x${r.height}`;
    return presets.some((p) => p.key === key) ? key : "custom";
}

function parseSpinNumber(data) {
    const raw = data.value ?? data.displayValue;
    if (raw === null || raw === undefined) return null;
    if (typeof raw === "string" && raw.trim() === "") return null;
    const value = typeof raw === "number" ? raw : Number(raw);
    return Number.isFinite(value) ? value : null;
}

function numericSpinValue(data) {
    const value = parseSpinNumber(data);
    return value === null ? null : Math.round(value);
}

function evenSpinValue(data, min, max) {
    const value = parseSpinNumber(data);
    if (value === null) return null;
    const even = Math.ceil(value / 2) * 2;
    return Math.max(min, Math.min(max, even));
}

function presetLabel(p, t) {
    return `${p.width}×${p.height}${p.native ? ` (${t("native")})` : ""}`;
}

function stripDevicePrefix(deviceName) {
    return String(deviceName ?? "").replace(/^\\\\\.\\/, "");
}

function findMonitorByDevice(targetMonitor, monitors) {
    if (!targetMonitor) return null;
    const needle = targetMonitor.trim().toLowerCase();
    return monitors.find((m) => m.device_name.trim().toLowerCase() === needle) ?? null;
}

function formatMonitorChoice(m, t) {
    const name = stripDevicePrefix(m.device_name);
    const primary = m.is_primary ? ` (${t("monitorPrimaryTag")})` : "";
    return `${name} · ${m.width}×${m.height}${primary}`;
}

function resolveSelectedMonitorLabel(targetMonitor, monitors, t) {
    if (!targetMonitor) return t("primaryMonitorAuto");
    const matched = findMonitorByDevice(targetMonitor, monitors);
    if (matched) return formatMonitorChoice(matched, t);
    return t("monitorDisconnected", { name: stripDevicePrefix(targetMonitor) });
}

function resolveMonitorShortName(targetMonitor, monitors, t) {
    if (!targetMonitor) return t("primaryMonitor");
    const matched = findMonitorByDevice(targetMonitor, monitors);
    return stripDevicePrefix(matched ? matched.device_name : targetMonitor);
}

function topologyLabel(topology, t) {
    if (topology === "duplicate") return t("duplicate");
    if (topology === "pen_only") return t("penOnly");
    return t("extend");
}

function sessionParamsSignature(s) {
    if (!s) return "";
    const vr = s.vdd_resolution ?? DEFAULT_RESOLUTION;
    const dr = normalizeDuplicateResolution(s.duplicate_resolution);
    return JSON.stringify([
        vr.width, vr.height,
        dr.mode,
        dr.mode === "fixed" ? dr.width : null,
        dr.mode === "fixed" ? dr.height : null,
        s.target_monitor ?? null,
        s.fps, s.codec, s.bitrate_bps,
        s.hud_enabled !== false,
    ]);
}

function computeAutoSaveKey(s, slots) {
    if (!s) return "";
    const { topology: _ignored, ...rest } = s;
    return JSON.stringify({ settings: rest, slots });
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
    connected: "var(--pf-phase-connected)",
    waiting: "var(--pf-phase-waiting)",
    connecting: "var(--pf-phase-waiting)",
    preparing: "var(--pf-phase-idle)",
    stopped: "var(--pf-phase-idle)",
    error: "var(--pf-phase-error)",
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
    if (!step || typeof step !== "object") return { kind: "key_tap", keys: [] };
    const kind = step.kind ?? step.op;
    switch (kind) {
        case "key_tap":
        case "key_down":
        case "key_up": {
            const keys = Array.isArray(step.keys) && step.keys.length > 0
                ? step.keys.filter(Boolean)
                : typeof step.key === "string" && step.key
                    ? splitKeySpecToKeys(step.key)
                    : [];
            return { kind, keys };
        }
        case "mouse_tap":
        case "mouse_down":
        case "mouse_up":
            return { kind, button: step.button ?? "left" };
        case "delay_ms": {
            const ms = Number(step.ms);
            return { kind: "delay_ms", ms: Number.isFinite(ms) ? Math.max(0, Math.min(5000, Math.round(ms))) : 50 };
        }
        default:
            return { kind: "key_tap", keys: [] };
    }
}

function serializeMacroStep(step) {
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
            return { kind: "delay_ms", ms: Number.isFinite(ms) ? Math.max(0, Math.min(5000, Math.round(ms))) : 0 };
        }
        default:
            return { kind: "delay_ms", ms: 0 };
    }
}

function createMacroId() {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
        return `macro_${crypto.randomUUID().slice(0, 8)}`;
    }
    return `macro_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

function normalizeMacroDef(m) {
    if (!m || typeof m !== "object") {
        return { id: createMacroId(), name: "", steps: [] };
    }
    return {
        id: typeof m.id === "string" && m.id.trim() ? m.id.trim() : createMacroId(),
        name: typeof m.name === "string" ? m.name : "",
        steps: Array.isArray(m.steps) ? m.steps.slice(0, MAX_MACRO_STEPS).map(normalizeMacroStep) : [],
    };
}

function serializeMacroDef(m) {
    return {
        id: m.id,
        name: m.name ?? "",
        steps: Array.isArray(m.steps) ? m.steps.slice(0, MAX_MACRO_STEPS).map(serializeMacroStep) : [],
    };
}

function cloneMacroDef(m) {
    const norm = normalizeMacroDef(m);
    return {
        id: norm.id,
        name: norm.name,
        steps: norm.steps.map((st) => ({ ...st, ...(st.keys ? { keys: [...st.keys] } : {}) })),
    };
}

function macrosEqual(a, b) {
    if (!a && !b) return true;
    if (!a || !b) return false;
    return JSON.stringify(serializeMacroDef(a)) === JSON.stringify(serializeMacroDef(b));
}

function macroListsEqual(a, b) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
        if (!macrosEqual(a[i], b[i])) return false;
    }
    return true;
}

/** A Rust `Binding` value as editor state (normalizing legacy variants). */
function bindingToState(binding) {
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

function stateToBinding(s) {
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
            return s.macroId
                ? { kind: "macro", macro_id: s.macroId }
                : { kind: "macro" };
        default:
            return { kind: "none" };
    }
}

// ---------- small building blocks ----------

function Segmented({ label, value, options, onChange, compact = false, className, styles }) {
    return (
        <div role="radiogroup" aria-label={label} className={mergeClasses(styles.seg, className)}>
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

function eventToPenflowKey(e) {
    const code = e.code || "";
    const codeMap = {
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
    if (codeMap[code]) return codeMap[code];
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

function ShortcutRecordButton({
    onCapture,
    onCapturingChange,
    onLiveKeysChange,
    onEscapeCancel,
    t,
    styles,
}) {
    const [capturing, setCapturing] = useState(false);
    const pressedCodesRef = useRef(new Set());
    const heldModsRef = useRef(new Set());

    const setCapturingState = useCallback(
        (next) => {
            setCapturing(next);
            onCapturingChange?.(next);
        },
        [onCapturingChange],
    );

    const reset = useCallback(() => {
        pressedCodesRef.current.clear();
        heldModsRef.current.clear();
        onLiveKeysChange?.([]);
        setCapturingState(false);
    }, [onLiveKeysChange, setCapturingState]);

    useEffect(() => () => {
        onLiveKeysChange?.([]);
        onCapturingChange?.(false);
    }, [onCapturingChange, onLiveKeysChange]);

    const start = () => {
        pressedCodesRef.current.clear();
        heldModsRef.current.clear();
        onLiveKeysChange?.([]);
        setCapturingState(true);
    };

    const orderedHeldMods = (modSet) =>
        MODIFIER_TOKENS.filter((tok) => modSet.has(tok));

    const onKeyDown = (e) => {
        e.preventDefault();
        e.stopPropagation();
        if (e.repeat) return;

        const noMods = !e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey;
        if (e.key === "Escape" && noMods) {
            onEscapeCancel?.();
            reset();
            return;
        }

        const tok = eventToPenflowKey(e);
        pressedCodesRef.current.add(e.code || e.key);
        const modSet = new Set(heldModsRef.current);
        if (e.ctrlKey && !modSet.has("LCtrl") && !modSet.has("RCtrl")) modSet.add("LCtrl");
        if (e.altKey && !modSet.has("LAlt") && !modSet.has("RAlt")) modSet.add("LAlt");
        if (e.shiftKey && !modSet.has("LShift") && !modSet.has("RShift")) modSet.add("LShift");
        if (e.metaKey && !modSet.has("LWin") && !modSet.has("RWin")) modSet.add("LWin");

        if (MOD_ORDER.includes(tok)) {
            modSet.add(LEGACY_MOD_TO_LEFT[tok] ?? tok);
            heldModsRef.current = modSet;
            onLiveKeysChange?.(orderedHeldMods(modSet));
            return;
        }

        if (tok) {
            onCapture([...orderedHeldMods(modSet), tok]);
        }
        reset();
    };

    const onKeyUp = (e) => {
        e.preventDefault();
        e.stopPropagation();
        pressedCodesRef.current.delete(e.code || e.key);
        if (pressedCodesRef.current.size === 0 && heldModsRef.current.size > 0) {
            onCapture(orderedHeldMods(heldModsRef.current));
            reset();
        }
    };

    const onBlur = () => {
        if (heldModsRef.current.size > 0) {
            onCapture(orderedHeldMods(heldModsRef.current));
        }
        reset();
    };

    return (
        <button
            type="button"
            className={mergeClasses(styles.modBtn, capturing && styles.keyCaptureActive)}
            onClick={capturing ? reset : start}
            onKeyDown={capturing ? onKeyDown : undefined}
            onKeyUp={capturing ? onKeyUp : undefined}
            onBlur={capturing ? onBlur : undefined}
        >
            {capturing ? t("macroRecording") : t("macroRecord")}
        </button>
    );
}

function ShortcutPickerButton({
    keys = [],
    onChange,
    open,
    onOpenChange,
    t,
    styles,
}) {
    const [internalOpen, setInternalOpen] = useState(false);
    const [query, setQuery] = useState("");
    const [activeCat, setActiveCat] = useState("all");
    const [isRecording, setIsRecording] = useState(false);
    const [liveKeys, setLiveKeys] = useState([]);
    const isRecordingRef = useRef(false);
    const escapeHandledRef = useRef(false);

    const isControlled = open !== undefined;
    const isOpen = isControlled ? open : internalOpen;

    useEffect(() => {
        if (!isOpen) {
            setQuery("");
            setActiveCat("all");
            setIsRecording(false);
            setLiveKeys([]);
        }
    }, [isOpen]);

    const setIsOpen = useCallback(
        (next) => {
            if (!isControlled) setInternalOpen(next);
            onOpenChange?.(next);
        },
        [isControlled, onOpenChange],
    );

    const handleCapturingChange = useCallback((active) => {
        isRecordingRef.current = active;
        setIsRecording(active);
        if (!active) setLiveKeys([]);
    }, []);

    const handleRecordEscape = useCallback(() => {
        escapeHandledRef.current = true;
        setTimeout(() => {
            escapeHandledRef.current = false;
        }, 0);
    }, []);

    const selectedMods = useMemo(() => {
        const set = new Set();
        for (const raw of keys) {
            const mapped = LEGACY_MOD_TO_LEFT[raw] ?? raw;
            if (MODIFIER_TOKENS.includes(mapped)) {
                set.add(mapped);
            }
        }
        return set;
    }, [keys]);

    const selectedKeys = useMemo(
        () => keys.filter((k) => !MOD_ORDER.includes(k)),
        [keys],
    );

    const emitCombo = (nextModsSet, nextKeysList) => {
        const orderedMods = MODIFIER_TOKENS.filter((tok) => nextModsSet.has(tok));
        onChange([...orderedMods, ...nextKeysList]);
    };

    const toggleModifier = (token) => {
        const nextMods = new Set(selectedMods);
        if (nextMods.has(token)) nextMods.delete(token);
        else nextMods.add(token);
        emitCombo(nextMods, selectedKeys);
    };

    const toggleKey = (token) => {
        const nextKeys = selectedKeys.includes(token)
            ? selectedKeys.filter((k) => k !== token)
            : [...selectedKeys, token];
        emitCombo(selectedMods, nextKeys);
    };

    const orderedDisplayTokens = [
        ...MODIFIER_TOKENS.filter((tok) => selectedMods.has(tok)),
        ...selectedKeys,
    ];

    const categoryOptions = useMemo(
        () => [
            { id: "all", label: t("keyCatAll") },
            ...KEY_GROUPS.map((g) => ({ id: g.id, label: t(g.labelKey) })),
        ],
        [t],
    );
    const activeCatLabel =
        (categoryOptions.find((c) => c.id === activeCat) ?? categoryOptions[0]).label;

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

    const triggerSummary = orderedDisplayTokens.length === 0 ? (
        <span className={styles.shortcutPlaceholder}>{t("setKey")}</span>
    ) : (
        <span>{orderedDisplayTokens.join(" + ")}</span>
    );

    const headerSummary = isRecording ? (
        liveKeys.length > 0 ? (
            <>
                {liveKeys.map((tok, i) => (
                    <React.Fragment key={tok}>
                        {i > 0 && <span className={styles.shortcutPlaceholder}>+</span>}
                        <span className={mergeClasses(styles.keycap, styles.keycapLive)}>
                            {tok}
                        </span>
                    </React.Fragment>
                ))}
                <span className={styles.shortcutPlaceholder}>+ …</span>
            </>
        ) : (
            <span className={styles.shortcutPlaceholder}>{t("macroPressShortcut")}</span>
        )
    ) : orderedDisplayTokens.length === 0 ? (
        <span className={styles.shortcutPlaceholder}>{t("setKey")}</span>
    ) : (
        orderedDisplayTokens.map((tok, i) => {
            const isMod = selectedMods.has(tok);
            return (
                <React.Fragment key={tok}>
                    {i > 0 && <span className={styles.shortcutPlaceholder}>+</span>}
                    <button
                        type="button"
                        className={mergeClasses(styles.keycap, styles.keycapBtn)}
                        aria-label={`${t("clear")} ${tok}`}
                        onClick={() => (isMod ? toggleModifier(tok) : toggleKey(tok))}
                    >
                        <span>{tok}</span>
                        <span style={{ display: "inline-flex", color: tokens.colorNeutralForeground2 }}>
                            <DismissIcon size={10} />
                        </span>
                    </button>
                </React.Fragment>
            );
        })
    );

    return (
        <div className={styles.shortcutInlineWrap}>
            <button
                type="button"
                className={mergeClasses(
                    styles.shortcutTriggerBtn,
                    isOpen && styles.keyCaptureActive,
                )}
                onClick={() => setIsOpen(true)}
            >
                {triggerSummary}
            </button>

            <Dialog
                open={isOpen}
                onOpenChange={(e, data) => {
                    if (
                        !data.open &&
                        (data.type === "escapeKeyDown" || (e?.type === "keydown" && e?.key === "Escape")) &&
                        (isRecordingRef.current || escapeHandledRef.current)
                    ) {
                        return;
                    }
                    setIsOpen(data.open);
                }}
            >
                <DialogSurface
                    className={styles.overlaySurface}
                    backdrop={{ className: styles.overlayBackdrop }}
                    aria-label={t("kindShortcut")}
                >
                    <div className={styles.overlayHeader}>
                        <div className={styles.overlayHeaderSummary}>{headerSummary}</div>
                        <div className={styles.rowControl}>
                            {orderedDisplayTokens.length > 0 && !isRecording && (
                                <Button
                                    appearance="subtle"
                                    size="small"
                                    style={{ minWidth: "auto", paddingLeft: "8px", paddingRight: "8px" }}
                                    onClick={() => onChange([])}
                                >
                                    {t("clear")}
                                </Button>
                            )}
                            <ShortcutRecordButton
                                onCapture={onChange}
                                onCapturingChange={handleCapturingChange}
                                onLiveKeysChange={setLiveKeys}
                                onEscapeCancel={handleRecordEscape}
                                t={t}
                                styles={styles}
                            />
                            <Button
                                appearance="subtle"
                                size="small"
                                icon={<CheckIcon size={14} stroke="currentColor" />}
                                aria-label={t("shortcutClose")}
                                onClick={() => setIsOpen(false)}
                            />
                        </div>
                    </div>

                    <div className={styles.overlayBody}>
                        <div className={styles.overlayRowStack}>
                            <div className={styles.shortcutFilterRow}>
                                <Input
                                    style={{ flex: "1 1 160px", minWidth: 0 }}
                                    placeholder={t("shortcutSearchPlaceholder")}
                                    value={query}
                                    onChange={(_, d) => setQuery(d.value)}
                                    contentBefore={<SearchIcon />}
                                    contentAfter={
                                        query ? (
                                            <button
                                                type="button"
                                                className={styles.keycapRemove}
                                                aria-label={t("clear")}
                                                onClick={() => setQuery("")}
                                            >
                                                <DismissIcon />
                                            </button>
                                        ) : undefined
                                    }
                                />
                                <Dropdown
                                    aria-label={t("shortcutKeys")}
                                    className={styles.dropdownCompact}
                                    value={activeCatLabel}
                                    selectedOptions={[activeCat]}
                                    onOptionSelect={(_, d) => setActiveCat(d.optionValue)}
                                >
                                    {categoryOptions.map((c) => (
                                        <Option key={c.id} value={c.id}>{c.label}</Option>
                                    ))}
                                </Dropdown>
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
                                                            <span className={styles.keyOptionToken}>{item.label}</span>
                                                            {item.desc && (
                                                                <span className={styles.keyOptionDesc}>{item.desc}</span>
                                                            )}
                                                        </button>
                                                    );
                                                })}
                                            </div>
                                        </div>
                                    ))
                                )}
                            </div>
                        </div>

                        <div className={styles.overlayRow}>
                            <span className={styles.rowText}>{t("shortcutModifiers")}</span>
                            <div className={styles.modifierRow}>
                                {MODIFIER_ITEMS.map((m) => {
                                    const active = selectedMods.has(m.token);
                                    return (
                                        <button
                                            key={m.token}
                                            type="button"
                                            aria-pressed={active}
                                            title={m.desc}
                                            className={mergeClasses(
                                                styles.modToggle,
                                                active && styles.modToggleOn,
                                            )}
                                            onClick={() => toggleModifier(m.token)}
                                        >
                                            {m.label}
                                        </button>
                                    );
                                })}
                            </div>
                        </div>
                    </div>
                </DialogSurface>
            </Dialog>

            {orderedDisplayTokens.length > 0 && (
                <Button
                    appearance="subtle"
                    size="small"
                    icon={<DismissIcon />}
                    aria-label={t("clear")}
                    onClick={() => onChange([])}
                />
            )}
        </div>
    );
}

function SliderCombobox({
    ariaLabel,
    value,
    min,
    max,
    step = 1,
    unit,
    presets,
    onChange,
    styles,
}) {
    const [editingText, setEditingText] = useState(null);
    const [open, setOpen] = useState(false);

    const clamped = snapToStep(value, min, max, step);
    const displayValue = editingText !== null ? editingText : String(clamped);
    const selectedOptions = presets.includes(clamped) ? [String(clamped)] : [];

    // Omit `step` on <Slider> and map stepped ranges onto 0..N so Fluent UI
    // doesn't draw rail tickmarks (at 24..165 step=1 they obscure the track).
    const sliderMin = step > 1 ? 0 : min;
    const sliderMax = step > 1 ? Math.floor((max - min) / step) : max;
    const sliderValue = step > 1 ? Math.round((clamped - min) / step) : clamped;

    const parseValue = (raw) => {
        const escapedUnit = unit.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const stripped = raw
            .trim()
            .replace(new RegExp(`\\s*${escapedUnit}$`, "i"), "")
            .trim();
        if (stripped === "") return null;
        const n = Number(stripped);
        if (!Number.isFinite(n)) return null;
        return snapToStep(n, min, max, step);
    };

    const commit = (raw) => {
        const parsed = parseValue(raw);
        setEditingText(null);
        if (parsed !== null && parsed !== clamped) {
            onChange(parsed);
        }
    };

    return (
        <>
            {unit && (<span className={styles.sliderUnit}>{unit}</span>)}
            <Slider
                aria-label={ariaLabel}
                aria-valuetext={`${clamped} ${unit}`}
                className={styles.slider}
                min={sliderMin}
                max={sliderMax}
                value={sliderValue}
                onChange={(_, d) => {
                    setEditingText(null);
                    const next = step > 1 ? min + d.value * step : d.value;
                    if (next !== clamped) onChange(next);
                }}
            />
            <Combobox
                freeform
                aria-label={ariaLabel}
                className={styles.sliderCombo}
                input={{
                    className: styles.sliderComboInput,
                    inputMode: "numeric",
                    onFocus: (e) => e.currentTarget.select(),
                }}
                listbox={{ className: styles.sliderComboListbox }}
                open={open}
                onOpenChange={(ev, d) => {
                    // Keep the preset popup closed while the user is typing a number.
                    if (d.open && (ev?.type === "change" || ev?.type === "input")) return;
                    setOpen(d.open);
                }}
                value={displayValue}
                selectedOptions={selectedOptions}
                onInput={(e) => {
                    setEditingText(e.currentTarget.value);
                    if (open) setOpen(false);
                }}
                onOptionSelect={(_, d) => {
                    if (d.optionValue === undefined) return;
                    const n = snapToStep(d.optionValue, min, max, step);
                    setEditingText(null);
                    setOpen(false);
                    if (n !== clamped) onChange(n);
                }}
                onKeyDown={(e) => {
                    if (e.key === "Enter" && !open && editingText !== null) {
                        e.preventDefault();
                        commit(editingText);
                    } else if (e.key === "Escape") {
                        setEditingText(null);
                        setOpen(false);
                    }
                }}
                onBlur={() => {
                    if (editingText !== null) commit(editingText);
                }}
            >
                {presets.map((p) => (
                    <Option key={p} value={String(p)} text={String(p)}>
                        {String(p)}
                    </Option>
                ))}
            </Combobox>
        </>
    );
}

function ResolutionDropdown({
    ariaLabel,
    valueLabel,
    selectedKey,
    autoOptions = null,
    onSelect,
    t,
    styles,
}) {
    return (
        <Dropdown
            aria-label={ariaLabel}
            className={styles.resDropdown}
            value={valueLabel}
            selectedOptions={[selectedKey]}
            onOptionSelect={(_, d) => onSelect(d.optionValue)}
        >
            {autoOptions && (
                <OptionGroup label={t("resGroupAuto")}>
                    {autoOptions.map((o) => (
                        <Option key={o.value} value={o.value}>{o.label}</Option>
                    ))}
                </OptionGroup>
            )}
            {RESOLUTION_GROUPS.map((g) => (
                <OptionGroup key={g.key} label={t(g.labelKey)}>
                    {g.presets.map((p) => (
                        <Option key={p.key} value={p.key}>{presetLabel(p, t)}</Option>
                    ))}
                </OptionGroup>
            ))}
            <Option value="custom">{t("custom")}</Option>
        </Dropdown>
    );
}

function CustomResolutionRow({ width, height, onChangeWidth, onChangeHeight, t, styles }) {
    return (
        <Row title={t("custom")} styles={styles}>
            <SpinButton
                aria-label={t("width")}
                className={styles.spin}
                value={width}
                min={MIN_VDD_WIDTH}
                max={MAX_VDD_WIDTH}
                step={2}
                onChange={(_, d) => {
                    const v = evenSpinValue(d, MIN_VDD_WIDTH, MAX_VDD_WIDTH);
                    if (v !== null) onChangeWidth(v);
                }}
            />
            <span className={styles.times}>×</span>
            <SpinButton
                aria-label={t("height")}
                className={styles.spin}
                value={height}
                min={MIN_VDD_HEIGHT}
                max={MAX_VDD_HEIGHT}
                step={2}
                onChange={(_, d) => {
                    const v = evenSpinValue(d, MIN_VDD_HEIGHT, MAX_VDD_HEIGHT);
                    if (v !== null) onChangeHeight(v);
                }}
            />
        </Row>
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
    const {
        t, styles, status, settings, monitors, lastError,
        onToggle, onConnect, onSelectTopology, onToggleDisableTouch,
    } = ctx;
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
        connected: [
            `${status.device_width}×${status.device_height}`,
            status.peer,
            status.pen && t("penVia", { pen: status.pen }),
        ].filter(Boolean).join(" · "),
        waiting: t("subWaiting"),
        preparing: t("subPreparing"),
        connecting: status.peer ?? "",
        stopped: t("subStopped"),
        error: t("subError"),
    }[ph];
    const iconColors = {
        connected: ["var(--pf-hero-ok-bg)", "var(--pf-hero-ok-fg)"],
        error: ["var(--pf-hero-err-bg)", "var(--pf-hero-err-fg)"],
    }[ph] ?? ["var(--pf-icon-idle-bg)", tokens.colorNeutralForeground2];
    const actionable = ph === "connected" || ph === "error" || ph === "waiting" || ph === "stopped";

    const topology = settings.topology ?? "extend";
    const isPenOnly = topology === "pen_only";
    const vddRes = settings.vdd_resolution ?? DEFAULT_RESOLUTION;
    const dupRes = normalizeDuplicateResolution(settings.duplicate_resolution);
    const dupSummary = duplicateResolutionSummary(dupRes, vddRes, status, t);
    const monitorShortName = resolveMonitorShortName(settings.target_monitor, monitors, t);
    const videoSummary = isPenOnly
        ? t("penOnlyVideo")
        : topology === "duplicate"
            ? `${monitorShortName} (${dupSummary}) · ${settings.fps} fps`
            : `${vddRes.width}×${vddRes.height} · ${settings.fps} fps`;
    const codecSummary = isPenOnly
        ? "—"
        : `${settings.codec === "hevc" ? "HEVC" : "H.264"} · ${bpsToMbps(settings.bitrate_bps)} Mbps`;
    const modeOptions = topologyOptions(t);

    return (
        <>
            {ctx.banners}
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
                        className={ph !== "stopped" ? styles.pauseBtn : undefined}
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
                    <div className={styles.tileLabel}>{t("tileMode")}</div>
                    <div className={styles.tileValue}>{topologyLabel(topology, t)}</div>
                </div>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileVideo")}</div>
                    <div className={styles.tileValue} title={videoSummary}>{videoSummary}</div>
                </div>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileCodec")}</div>
                    <div className={styles.tileValue}>{codecSummary}</div>
                </div>
            </div>
            <section className={styles.card}>
                <Row title={t("mode")} styles={styles}>
                    <Segmented
                        label={t("mode")}
                        value={topology}
                        options={modeOptions}
                        onChange={onSelectTopology}
                        styles={styles}
                    />
                </Row>
                <SwitchRow
                    title={t("blockTouch")}
                    checked={settings.disable_touch === true}
                    onChange={onToggleDisableTouch}
                    styles={styles}
                />
            </section>
        </>
    );
}

function DisplayPage({ ctx }) {
    const {
        t, styles, status, settings, setSettings, monitors,
        onSelectTopology, onToggleDisableTouch,
    } = ctx;
    const topology = settings.topology ?? "extend";
    const isExtend = topology === "extend";
    const isDuplicate = topology === "duplicate";
    const isPenOnly = topology === "pen_only";

    const dupRes = normalizeDuplicateResolution(settings.duplicate_resolution);
    const matchedDupKey = duplicateResolutionKey(dupRes);

    const res = settings.vdd_resolution ?? DEFAULT_RESOLUTION;
    const matchedResKey = resolutionKey(res);
    const [customRes, setCustomRes] = useState(() => matchedResKey === "custom");
    const resKey = customRes ? "custom" : matchedResKey;
    const resPreset = RESOLUTION_PRESETS.find((p) => p.key === resKey);
    const resLabel = resPreset ? presetLabel(resPreset, t) : t("custom");
    const setRes = (next) =>
        setSettings((prev) => (prev ? { ...prev, vdd_resolution: next } : prev));

    const [customDupRes, setCustomDupRes] = useState(() => matchedDupKey === "custom");
    const dupKey = customDupRes && dupRes.mode === "fixed" ? "custom" : matchedDupKey;
    const dupPreset = RESOLUTION_PRESETS.find((p) => p.key === dupKey);
    const dupLabel = dupKey === "auto_match_extend"
        ? t("dupResAutoMatchExtend")
        : dupKey === "auto_native"
            ? t("dupResAutoNative")
            : dupPreset
                ? presetLabel(dupPreset, t)
                : t("custom");
    const setDupRes = (next) =>
        setSettings((prev) => (prev ? { ...prev, duplicate_resolution: next } : prev));

    const seedCustomDupDims = () => {
        if (dupRes.mode === "fixed") return { width: dupRes.width, height: dupRes.height };
        if (dupRes.mode === "native" && status?.state === "connected"
            && status.device_width >= MIN_VDD_WIDTH && status.device_height >= MIN_VDD_HEIGHT) {
            return {
                width: status.device_width & ~1,
                height: status.device_height & ~1,
            };
        }
        return { width: res.width, height: res.height };
    };

    const matchedMonitor = findMonitorByDevice(settings.target_monitor, monitors);
    const hasDisconnectedMonitor = !!settings.target_monitor && !matchedMonitor;
    const selectedMonitorValue = settings.target_monitor
        ? (matchedMonitor ? matchedMonitor.device_name : settings.target_monitor)
        : PRIMARY_MONITOR_SENTINEL;
    const selectedMonitorLabel = resolveSelectedMonitorLabel(settings.target_monitor, monitors, t);

    const mbps = bpsToMbps(settings.bitrate_bps);
    const modeOptions = topologyOptions(t);

    return (
        <>
            {ctx.banners}
            <section className={styles.card}>
                <Row title={t("mode")} styles={styles}>
                    <Segmented
                        label={t("mode")}
                        value={topology}
                        options={modeOptions}
                        onChange={onSelectTopology}
                        styles={styles}
                    />
                </Row>
                {!isExtend && (
                    <Row title={t("targetMonitor")} styles={styles}>
                        <Dropdown
                            aria-label={t("targetMonitor")}
                            className={styles.resDropdown}
                            value={selectedMonitorLabel}
                            selectedOptions={[selectedMonitorValue]}
                            onOptionSelect={(_, d) => {
                                const next = d.optionValue === PRIMARY_MONITOR_SENTINEL
                                    ? null
                                    : d.optionValue;
                                setSettings((prev) =>
                                    prev ? { ...prev, target_monitor: next } : prev,
                                );
                            }}
                        >
                            <Option value={PRIMARY_MONITOR_SENTINEL}>
                                {t("primaryMonitorAuto")}
                            </Option>
                            {monitors.map((m) => (
                                <Option key={m.device_name} value={m.device_name}>
                                    {formatMonitorChoice(m, t)}
                                </Option>
                            ))}
                            {hasDisconnectedMonitor && (
                                <Option value={settings.target_monitor}>
                                    {t("monitorDisconnected", {
                                        name: stripDevicePrefix(settings.target_monitor),
                                    })}
                                </Option>
                            )}
                        </Dropdown>
                    </Row>
                )}
                {isExtend && (
                    <Row title={t("resolution")} styles={styles}>
                        <ResolutionDropdown
                            ariaLabel={t("resolution")}
                            valueLabel={resLabel}
                            selectedKey={resKey}
                            onSelect={(val) => {
                                const p = RESOLUTION_PRESETS.find((x) => x.key === val);
                                if (p) {
                                    setCustomRes(false);
                                    if (p.width !== res.width || p.height !== res.height) {
                                        setRes({ width: p.width, height: p.height });
                                    }
                                } else {
                                    setCustomRes(true);
                                }
                            }}
                            t={t}
                            styles={styles}
                        />
                    </Row>
                )}
                {isExtend && resKey === "custom" && (
                    <CustomResolutionRow
                        width={res.width}
                        height={res.height}
                        onChangeWidth={(width) => setRes({ ...res, width })}
                        onChangeHeight={(height) => setRes({ ...res, height })}
                        t={t}
                        styles={styles}
                    />
                )}
                {isDuplicate && (
                    <Row title={t("duplicateResolution")} desc={t("duplicateResolutionDesc")} styles={styles}>
                        <ResolutionDropdown
                            ariaLabel={t("duplicateResolution")}
                            valueLabel={dupLabel}
                            selectedKey={dupKey}
                            autoOptions={[
                                { value: "auto_match_extend", label: t("dupResAutoMatchExtend") },
                                { value: "auto_native", label: t("dupResAutoNative") },
                            ]}
                            onSelect={(val) => {
                                if (val === "auto_match_extend") {
                                    setCustomDupRes(false);
                                    setDupRes({ mode: "match_extend" });
                                    return;
                                }
                                if (val === "auto_native") {
                                    setCustomDupRes(false);
                                    setDupRes({ mode: "native" });
                                    return;
                                }
                                const p = RESOLUTION_PRESETS.find((x) => x.key === val);
                                if (p) {
                                    setCustomDupRes(false);
                                    setDupRes({ mode: "fixed", width: p.width, height: p.height });
                                } else {
                                    const seed = seedCustomDupDims();
                                    setCustomDupRes(true);
                                    setDupRes({ mode: "fixed", ...seed });
                                }
                            }}
                            t={t}
                            styles={styles}
                        />
                    </Row>
                )}
                {isDuplicate && dupKey === "custom" && dupRes.mode === "fixed" && (
                    <CustomResolutionRow
                        width={dupRes.width}
                        height={dupRes.height}
                        onChangeWidth={(width) => setDupRes({ mode: "fixed", width, height: dupRes.height })}
                        onChangeHeight={(height) => setDupRes({ mode: "fixed", width: dupRes.width, height })}
                        t={t}
                        styles={styles}
                    />
                )}
                <SwitchRow
                    title={t("blockTouch")}
                    checked={settings.disable_touch === true}
                    onChange={onToggleDisableTouch}
                    styles={styles}
                />
            </section>
            {!isPenOnly && (
                <section className={styles.card}>
                    <Row title={t("fps")} styles={styles}>
                        <SliderCombobox
                            ariaLabel={t("fps")}
                            value={settings.fps}
                            min={MIN_FPS}
                            max={MAX_FPS}
                            step={1}
                            unit="Hz"
                            presets={FPS_PRESETS}
                            onChange={(fps) =>
                                setSettings((prev) => (prev ? { ...prev, fps } : prev))
                            }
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
                            onChange={(v) => setSettings((prev) => (prev ? { ...prev, codec: v } : prev))}
                            styles={styles}
                        />
                    </Row>
                    <Row title={t("bitrate")} styles={styles}>
                        <SliderCombobox
                            ariaLabel={t("bitrate")}
                            value={mbps}
                            min={MIN_BITRATE_MBPS}
                            max={MAX_BITRATE_MBPS}
                            step={5}
                            unit="Mbps"
                            presets={BITRATE_PRESETS}
                            onChange={(nextMbps) =>
                                setSettings((prev) =>
                                    prev ? { ...prev, bitrate_bps: nextMbps * 1_000_000 } : prev,
                                )
                            }
                            styles={styles}
                        />
                    </Row>
                </section>
            )}
        </>
    );
}

function BindingRow({ label, slot, onChange, macros, onEditMacros, t, styles }) {
    const [shortcutOpen, setShortcutOpen] = useState(false);

    const kinds = [
        ["none", t("kindNone")],
        ["shortcut", t("kindShortcut")],
        ["mouse", t("kindMouse")],
        ["macro", t("kindMacro")],
        ["barrel", t("kindBarrel")],
        ["eraser", t("kindEraser")],
    ];
    const kindLabel = (kinds.find(([k]) => k === slot.kind) ?? [null, slot.kind])[1];

    const mouseButtons = mouseButtonOptions(t);
    const mouseLabel = (mouseButtons.find(([b]) => b === slot.mouse) ?? mouseButtons[0])[1];

    let detail = null;
    if (slot.kind === "barrel") {
        detail = <span className={styles.inlineDesc}>{t("barrelDesc")}</span>;
    } else if (slot.kind === "shortcut" || slot.kind === "mouse") {
        detail = (
            <>
                {slot.kind === "shortcut" ? (
                    <ShortcutPickerButton
                        keys={slot.keys ?? []}
                        open={shortcutOpen}
                        onOpenChange={setShortcutOpen}
                        onChange={(nextKeys) => onChange({ ...slot, keys: nextKeys })}
                        t={t}
                        styles={styles}
                    />
                ) : (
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
                    className={styles.alignEnd}
                    styles={styles}
                />
            </>
        );
    } else if (slot.kind === "macro") {
        const selectedMacro = macros.find((m) => m.id === slot.macroId) ?? null;
        const macroDisplayValue = selectedMacro
            ? `${selectedMacro.name.trim() || t("macroUntitled")} (${t("macroStepsCount", { count: selectedMacro.steps.length })})`
            : macros.length === 0
                ? t("macroNoneCreated")
                : t("macroSelectPrompt");
        detail = (
            <Dropdown
                aria-label={t("kindMacro")}
                className={styles.dropdown}
                value={macroDisplayValue}
                selectedOptions={selectedMacro ? [selectedMacro.id] : []}
                onOptionSelect={(_, d) => {
                    const val = d.optionValue;
                    if (val === "__edit_macros__") {
                        onEditMacros(selectedMacro?.id ?? null);
                        return;
                    }
                    onChange({ ...slot, macroId: val });
                }}
            >
                {macros.map((m) => (
                    <Option key={m.id} value={m.id}>
                        {`${m.name.trim() || t("macroUntitled")} (${t("macroStepsCount", { count: m.steps.length })})`}
                    </Option>
                ))}
                <Option value="__edit_macros__">{t("macroEditOption")}</Option>
            </Dropdown>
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
                            if (nextKind === "shortcut") {
                                requestAnimationFrame(() => setShortcutOpen(true));
                            } else {
                                setShortcutOpen(false);
                            }
                            if (nextKind === "macro") {
                                const hasValid = macros.some((m) => m.id === slot.macroId);
                                const nextMacroId = hasValid ? slot.macroId : (macros[0]?.id ?? "");
                                onChange({ ...slot, kind: nextKind, macroId: nextMacroId });
                            } else {
                                onChange({ ...slot, kind: nextKind });
                            }
                        }}
                    >
                        {kinds.map(([k, l]) => (
                            <Option key={k} value={k}>{l}</Option>
                        ))}
                    </Dropdown>
                    {detail}
                </div>
            </div>
        </div>
    );
}

function PenPage({ ctx }) {
    const {
        t,
        styles,
        slots,
        setSlots,
        macros,
        openMacrosPage,
        settings,
        setSettings,
        draftCurve,
        setDraftCurve,
        previewPressureCurve,
        previewTiltSensitivity,
    } = ctx;
    const labels = buttonLabels(t);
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
    const tilt = Math.min(2.0, Math.max(0, rawTilt));

    const applyTilt = (next) => {
        previewTiltSensitivity(next);
        setSettings((prev) => ({ ...prev, tilt_sensitivity: next }));
    };

    const tiltSliderWrapRef = useRef(null);
    const tiltDoubleClickArmedRef = useRef(false);

    const isPointOnSliderThumb = (e) => {
        const thumb = tiltSliderWrapRef.current?.querySelector(".fui-Slider__thumb");
        if (!thumb) return false;
        const r = thumb.getBoundingClientRect();
        const pad = 4;
        return (
            e.clientX >= r.left - pad &&
            e.clientX <= r.right + pad &&
            e.clientY >= r.top - pad &&
            e.clientY <= r.bottom + pad
        );
    };

    const onTiltSliderMouseDown = (e) => {
        if (e.button !== 0) return;
        if (e.detail === 1) {
            tiltDoubleClickArmedRef.current = isPointOnSliderThumb(e);
        }
    };

    const onTiltSliderDoubleClick = (e) => {
        const armed = tiltDoubleClickArmedRef.current;
        tiltDoubleClickArmedRef.current = false;
        if (armed && isPointOnSliderThumb(e)) {
            e.preventDefault();
            applyTilt(1.0);
        }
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
                        macros={macros}
                        onEditMacros={openMacrosPage}
                        t={t}
                        styles={styles}
                    />
                ))}
            </section>
            <section className={styles.card}>
                <Row title={t("pressureCurve")} styles={styles}>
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
                <Row title={t("tiltSensitivity")} styles={styles}>
                    <div
                        ref={tiltSliderWrapRef}
                        className={styles.sliderWrap}
                        onMouseDownCapture={onTiltSliderMouseDown}
                        onDoubleClick={onTiltSliderDoubleClick}
                    >
                        <span className={styles.sliderCenterNotch} aria-hidden="true" />
                        <Slider
                            aria-label={t("tiltSensitivity")}
                            aria-valuetext={`${tilt.toFixed(2)}×`}
                            className={styles.slider}
                            min={0}
                            max={40}
                            value={Math.round(tilt * 20)}
                            onChange={(_, d) => applyTilt(Number((d.value * 0.05).toFixed(2)))}
                        />
                    </div>
                    <span className={styles.sliderValue}>{tilt.toFixed(2)}×</span>
                </Row>
            </section>
        </>
    );
}

function MacrosPage({ ctx }) {
    const {
        t, styles, macros, setMacros, draftMacros, setDraftMacros,
        slots, setSlots, selectedMacroId, setSelectedMacroId,
    } = ctx;
    const [openShortcutStep, setOpenShortcutStep] = useState(null);

    useEffect(() => {
        setOpenShortcutStep(null);
    }, [selectedMacroId]);

    const savedList = macros;
    const savedById = useMemo(
        () => new Map(savedList.map((m) => [m.id, m])),
        [savedList],
    );
    const workingList = draftMacros ?? savedList;
    const isListDirty = draftMacros !== null && !macroListsEqual(draftMacros, savedList);

    const workingIds = useMemo(
        () => new Set(workingList.map((m) => m.id)),
        [workingList],
    );
    const deletedSavedMacros = useMemo(
        () => savedList.filter((m) => !workingIds.has(m.id)),
        [savedList, workingIds],
    );

    const activeId = workingList.some((m) => m.id === selectedMacroId)
        ? selectedMacroId
        : (workingList[0]?.id ?? null);
    const selectedMacro = workingList.find((m) => m.id === activeId) ?? null;

    const buttonLabels = [t("button1"), t("button2"), t("button3")];
    const assignedLabelsFor = (macroId) =>
        slots
            .map((sl, idx) => (sl.kind === "macro" && sl.macroId === macroId ? buttonLabels[idx] : null))
            .filter(Boolean);

    const mouseButtons = mouseButtonOptions(t);

    const macroOps = [
        ["key_shortcut", t("macroStepKeyTap")],
        ["mouse_action", t("kindMouse")],
        ["delay_ms", t("macroStepDelay")],
    ];

    const mutateDraftList = (updater) => {
        setDraftMacros((prev) => {
            const base = (prev ?? savedList).map(cloneMacroDef);
            const next = updater(base);
            return macroListsEqual(next, savedList) ? null : next;
        });
    };

    const updateSelectedMacro = (updater) => {
        if (!selectedMacro) return;
        const targetId = selectedMacro.id;
        mutateDraftList((list) =>
            list.map((m) => (m.id === targetId ? updater(m) : m)),
        );
    };

    const handleCreateMacro = () => {
        const id = createMacroId();
        const nextMacro = {
            id,
            name: t("macroDefaultName", { n: workingList.length + 1 }),
            steps: [],
        };
        mutateDraftList((list) => [...list, nextMacro]);
        setSelectedMacroId(id);
    };

    const handleDuplicateMacro = (macro) => {
        const id = createMacroId();
        const baseName = macro.name.trim() || t("macroUntitled");
        const copy = {
            id,
            name: `${baseName} (2)`,
            steps: macro.steps.map((st) => ({ ...st, ...(st.keys ? { keys: [...st.keys] } : {}) })),
        };
        mutateDraftList((list) => [...list, copy]);
        setSelectedMacroId(id);
    };

    const handleDeleteMacro = (macroId) => {
        const remaining = workingList.filter((m) => m.id !== macroId);
        mutateDraftList((list) => list.filter((m) => m.id !== macroId));
        if (activeId === macroId) {
            setSelectedMacroId(remaining[0]?.id ?? null);
        }
    };

    const handleRestoreMacro = (macro) => {
        mutateDraftList((list) => {
            if (list.some((m) => m.id === macro.id)) return list;
            const targetSavedIdx = savedList.findIndex((m) => m.id === macro.id);
            const restored = cloneMacroDef(macro);
            const insertIdx = list.findIndex((item) => {
                const itemSavedIdx = savedList.findIndex((m) => m.id === item.id);
                return itemSavedIdx !== -1 && itemSavedIdx > targetSavedIdx;
            });
            if (insertIdx === -1) return [...list, restored];
            return [...list.slice(0, insertIdx), restored, ...list.slice(insertIdx)];
        });
        setSelectedMacroId(macro.id);
    };

    const handleSaveMacros = () => {
        if (!isListDirty) return;
        const committed = workingList.map(cloneMacroDef);
        const committedIds = new Set(committed.map((m) => m.id));
        setMacros(committed);
        // Clear any pen button bindings referencing macros removed in this save.
        // React batches this with setMacros so persistSettings writes both together.
        setSlots((prev) => {
            const next = prev.map((sl) =>
                sl.kind === "macro" && sl.macroId && !committedIds.has(sl.macroId)
                    ? { ...sl, kind: "none", macroId: "" }
                    : sl,
            );
            return next.every((sl, i) => sl === prev[i]) ? prev : next;
        });
        setDraftMacros(null);
    };

    const handleRevertMacros = () => {
        setDraftMacros(null);
        setOpenShortcutStep(null);
        setSelectedMacroId((prev) =>
            savedList.some((m) => m.id === prev) ? prev : (savedList[0]?.id ?? null),
        );
    };

    const steps = selectedMacro?.steps ?? [];

    const updateStep = (idx, patch) => {
        updateSelectedMacro((m) => ({
            ...m,
            steps: m.steps.map((st, i) => (i === idx ? { ...st, ...patch } : st)),
        }));
    };

    const changeStepOp = (idx, op) => {
        if (op === "delay_ms" || op === "mouse_action") {
            setOpenShortcutStep((prev) => (prev === idx ? null : prev));
        }
        updateSelectedMacro((m) => {
            const cur = m.steps[idx];
            let nextStep;
            if (op === "delay_ms") {
                nextStep = { kind: "delay_ms", ms: cur?.ms ?? 50 };
            } else if (op === "mouse_action") {
                const nextKind =
                    cur?.kind === "mouse_down" || cur?.kind === "mouse_up" ? cur.kind : "mouse_tap";
                nextStep = { kind: nextKind, button: cur?.button ?? "left" };
            } else {
                const nextKind =
                    cur?.kind === "key_down" || cur?.kind === "key_up" ? cur.kind : "key_tap";
                const keys = Array.isArray(cur?.keys)
                    ? cur.keys
                    : cur?.key ? splitKeySpecToKeys(cur.key) : [];
                nextStep = { kind: nextKind, keys };
            }
            return { ...m, steps: m.steps.map((st, i) => (i === idx ? nextStep : st)) };
        });
    };

    const moveStep = (idx, dir) => {
        const target = idx + dir;
        if (target < 0 || target >= steps.length) return;
        setOpenShortcutStep((prev) => (prev === idx ? target : prev === target ? idx : prev));
        updateSelectedMacro((m) => {
            if (target < 0 || target >= m.steps.length) return m;
            const next = [...m.steps];
            [next[idx], next[target]] = [next[target], next[idx]];
            return { ...m, steps: next };
        });
    };

    const removeStep = (idx) => {
        setOpenShortcutStep((prev) => (prev === null || prev === idx ? null : prev > idx ? prev - 1 : prev));
        updateSelectedMacro((m) => ({ ...m, steps: m.steps.filter((_, i) => i !== idx) }));
    };

    const addStep = (step) => {
        if (!selectedMacro || steps.length >= MAX_MACRO_STEPS) return;
        const nextIdx = steps.length;
        updateSelectedMacro((m) =>
            m.steps.length >= MAX_MACRO_STEPS ? m : { ...m, steps: [...m.steps, step] },
        );
        if (step.kind.startsWith("key_")) {
            requestAnimationFrame(() => setOpenShortcutStep(nextIdx));
        }
    };

    return (
        <>
            <p className={styles.intro}>{t("macrosIntro")}</p>
            <section className={styles.card}>
                <div className={styles.macroHeaderBar}>
                    <div>{t("macroListTitle")}</div>
                    <Button appearance="primary" onClick={handleCreateMacro}>
                        {t("macroNew")}
                    </Button>
                </div>
                {workingList.length === 0 && deletedSavedMacros.length === 0 ? (
                    <div style={{ padding: "14px 0" }} className={styles.rowDesc}>
                        {t("macroListEmpty")}
                    </div>
                ) : (
                    <>
                        {workingList.map((m) => {
                            const isSelected = m.id === activeId;
                            const savedMatch = savedById.get(m.id);
                            const isNew = !savedMatch;
                            const isModified = !!savedMatch && !macrosEqual(m, savedMatch);
                            const assigned = assignedLabelsFor(m.id);
                            return (
                                <div
                                    key={m.id}
                                    role="button"
                                    tabIndex={0}
                                    aria-selected={isSelected}
                                    className={mergeClasses(styles.macroListRow, isSelected && styles.macroListRowOn)}
                                    onClick={() => setSelectedMacroId(m.id)}
                                    onKeyDown={(e) => {
                                        if (e.key === "Enter" || e.key === " ") {
                                            e.preventDefault();
                                            setSelectedMacroId(m.id);
                                        }
                                    }}
                                >
                                    <div className={styles.macroListMain}>
                                        <span className={styles.macroListName}>{m.name.trim() || t("macroUntitled")}</span>
                                        <span className={styles.macroBadge}>{t("macroStepsCount", { count: m.steps.length })}</span>
                                        {isNew && (
                                            <span className={mergeClasses(styles.macroBadge, styles.macroBadgeNew)}>
                                                {t("macroNewBadge")}
                                            </span>
                                        )}
                                        {isModified && (
                                            <span className={mergeClasses(styles.macroBadge, styles.macroBadgeDirty)}>
                                                {t("macroUnsaved")}
                                            </span>
                                        )}
                                        {assigned.length > 0 && (
                                            <span className={styles.rowDesc}>{t("macroAssignedTo", { buttons: assigned.join(", ") })}</span>
                                        )}
                                    </div>
                                    <div className={styles.rowControl} onClick={(e) => e.stopPropagation()}>
                                        <button type="button" className={styles.modBtn} onClick={() => handleDuplicateMacro(m)}>
                                            {t("macroDuplicate")}
                                        </button>
                                        <button type="button" className={styles.modBtn} onClick={() => handleDeleteMacro(m.id)}>
                                            {t("macroDelete")}
                                        </button>
                                    </div>
                                </div>
                            );
                        })}
                        {deletedSavedMacros.map((m) => {
                            const assigned = assignedLabelsFor(m.id);
                            return (
                                <div
                                    key={m.id}
                                    className={mergeClasses(styles.macroListRow, styles.macroListRowDeleted)}
                                >
                                    <div className={styles.macroListMain}>
                                        <span className={mergeClasses(styles.macroListName, styles.macroListNameDeleted)}>
                                            {m.name.trim() || t("macroUntitled")}
                                        </span>
                                        <span className={mergeClasses(styles.macroBadge, styles.macroBadgeDelete)}>
                                            {t("macroPendingDelete")}
                                        </span>
                                        {assigned.length > 0 && (
                                            <span className={styles.rowDesc}>
                                                {t("macroWillUnassign", { buttons: assigned.join(", ") })}
                                            </span>
                                        )}
                                    </div>
                                    <div className={styles.rowControl}>
                                        <button type="button" className={styles.modBtn} onClick={() => handleRestoreMacro(m)}>
                                            {t("macroRestore")}
                                        </button>
                                    </div>
                                </div>
                            );
                        })}
                    </>
                )}
            </section>

            {selectedMacro && (
                <section className={styles.card}>
                    <Row title={t("macroName")} styles={styles}>
                        <Input
                            aria-label={t("macroName")}
                            style={{ width: "240px" }}
                            placeholder={t("macroNamePlaceholder")}
                            value={selectedMacro.name}
                            onChange={(_, d) => updateSelectedMacro((m) => ({ ...m, name: d.value }))}
                        />
                        <Button onClick={() => handleDeleteMacro(selectedMacro.id)}>
                            {t("macroDelete")}
                        </Button>
                    </Row>
                    <div className={styles.macroEditorSteps}>
                        {steps.length === 0 ? (
                            <div className={styles.rowDesc}>{t("macroEmpty")}</div>
                        ) : (
                            steps.map((step, idx) => {
                                const isMouse = step.kind.startsWith("mouse_");
                                const isDelay = step.kind === "delay_ms";
                                const opValue = isDelay ? "delay_ms" : isMouse ? "mouse_action" : "key_shortcut";
                                const opLabel = (macroOps.find(([op]) => op === opValue) ?? macroOps[0])[1];
                                const stepMouseLabel = (mouseButtons.find(([b]) => b === step.button) ?? mouseButtons[0])[1];
                                const stepPickerOpen = !isDelay && !isMouse && openShortcutStep === idx;
                                const stepKeys = Array.isArray(step.keys) ? step.keys : (step.key ? splitKeySpecToKeys(step.key) : []);
                                const mouseActionValue =
                                    step.kind === "mouse_down" || step.kind === "mouse_up" ? step.kind : "mouse_tap";
                                const keyActionValue =
                                    step.kind === "key_down" || step.kind === "key_up" ? step.kind : "key_tap";
                                return (
                                    <div key={idx} className={styles.macroStepRow}>
                                        <span className={styles.macroStepIdx}>{idx + 1}.</span>
                                        <Dropdown
                                            aria-label={`#${idx + 1}`}
                                            className={styles.dropdownCompact}
                                            value={opLabel}
                                            selectedOptions={[opValue]}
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
                                                    if (v !== null) updateStep(idx, { ms: Math.max(0, Math.min(5000, v)) });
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
                                            <ShortcutPickerButton
                                                keys={stepKeys}
                                                open={stepPickerOpen}
                                                onOpenChange={(nextOpen) =>
                                                    setOpenShortcutStep((prev) =>
                                                        nextOpen ? idx : (prev === idx ? null : prev),
                                                    )
                                                }
                                                onChange={(nextKeys) => updateStep(idx, { keys: nextKeys })}
                                                t={t}
                                                styles={styles}
                                            />
                                        )}
                                        <div className={styles.macroStepRight}>
                                            {isMouse && (
                                                <Segmented
                                                    label={t("macroMouseAction")}
                                                    value={mouseActionValue}
                                                    options={[
                                                        { value: "mouse_tap", label: t("macroActionTap") },
                                                        { value: "mouse_down", label: t("macroActionDown") },
                                                        { value: "mouse_up", label: t("macroActionUp") },
                                                    ]}
                                                    onChange={(nextKind) =>
                                                        updateStep(idx, { kind: nextKind, button: step.button ?? "left" })
                                                    }
                                                    compact
                                                    styles={styles}
                                                />
                                            )}
                                            {!isDelay && !isMouse && (
                                                <Segmented
                                                    label={t("macroKeyAction")}
                                                    value={keyActionValue}
                                                    options={[
                                                        { value: "key_tap", label: t("macroActionTap") },
                                                        { value: "key_down", label: t("macroActionDown") },
                                                        { value: "key_up", label: t("macroActionUp") },
                                                    ]}
                                                    onChange={(nextKind) =>
                                                        updateStep(idx, { kind: nextKind, keys: stepKeys })
                                                    }
                                                    compact
                                                    styles={styles}
                                                />
                                            )}
                                            <div className={styles.macroStepActions}>
                                                <button type="button" className={styles.iconBtn} disabled={idx === 0} onClick={() => moveStep(idx, -1)} aria-label="↑">↑</button>
                                                <button type="button" className={styles.iconBtn} disabled={idx === steps.length - 1} onClick={() => moveStep(idx, 1)} aria-label="↓">↓</button>
                                                <button type="button" className={styles.iconBtn} onClick={() => removeStep(idx)} aria-label={t("clear")}>✕</button>
                                            </div>
                                        </div>
                                    </div>
                                );
                            })
                        )}
                        <div className={styles.macroAddBar}>
                            <button type="button" className={styles.modBtn} disabled={steps.length >= MAX_MACRO_STEPS} onClick={() => addStep({ kind: "key_tap", keys: [] })}>{t("macroAddKey")}</button>
                            <button type="button" className={styles.modBtn} disabled={steps.length >= MAX_MACRO_STEPS} onClick={() => addStep({ kind: "mouse_tap", button: "left" })}>{t("macroAddMouse")}</button>
                            <button type="button" className={styles.modBtn} disabled={steps.length >= MAX_MACRO_STEPS} onClick={() => addStep({ kind: "delay_ms", ms: 50 })}>{t("macroAddDelay")}</button>
                        </div>
                    </div>
                </section>
            )}
            <div className={styles.footer}>
                {isListDirty && <span>{t("macroUnsavedHint")}</span>}
                <div className={styles.footerEnd} style={{ display: "flex", gap: "8px" }}>
                    <Button disabled={!isListDirty} onClick={handleRevertMacros}>
                        {t("revertMacro")}
                    </Button>
                    <Button
                        appearance={isListDirty ? "primary" : "secondary"}
                        disabled={!isListDirty}
                        onClick={handleSaveMacros}
                    >
                        {t("saveMacro")}
                    </Button>
                </div>
            </div>
        </>
    );
}

function SystemPage({ ctx }) {
    const { t, styles, settings, updateSystemSetting, elevated } = ctx;
    const languages = [
        ["system", t("languageSystem")],
        ["en", "English"],
        ["zh", "简体中文"],
    ];
    const themes = [
        ["system", t("themeSystem")],
        ["light", t("themeLight")],
        ["dark", t("themeDark")],
    ];
    const language = settings.language ?? "system";
    const theme = settings.theme ?? "system";

    return (
        <>
            <section className={styles.card}>
                <SwitchRow
                    title={t("autostart")}
                    checked={settings.autostart}
                    onChange={(v) => updateSystemSetting("autostart", v)}
                    styles={styles}
                />
                <SwitchRow
                    title={t("runAsAdmin")}
                    desc={t("runAsAdminDesc", { now: elevated ? t("elevatedNow") : t("unelevatedNow") })}
                    checked={settings.run_as_admin}
                    onChange={(v) => updateSystemSetting("run_as_admin", v)}
                    styles={styles}
                />
                <SwitchRow
                    title={t("hud")}
                    desc={t("hudDesc")}
                    checked={settings.hud_enabled !== false}
                    onChange={(v) => updateSystemSetting("hud_enabled", v)}
                    styles={styles}
                />
                <Row title={t("language")} styles={styles}>
                    <Dropdown
                        aria-label={t("language")}
                        className={styles.dropdown}
                        value={(languages.find(([k]) => k === language) ?? languages[0])[1]}
                        selectedOptions={[language]}
                        onOptionSelect={(_, d) => updateSystemSetting("language", d.optionValue)}
                    >
                        {languages.map(([k, l]) => (
                            <Option key={k} value={k}>{l}</Option>
                        ))}
                    </Dropdown>
                </Row>
                <Row title={t("theme")} styles={styles}>
                    <Dropdown
                        aria-label={t("theme")}
                        className={styles.dropdown}
                        value={(themes.find(([k]) => k === theme) ?? themes[0])[1]}
                        selectedOptions={[theme]}
                        onOptionSelect={(_, d) => updateSystemSetting("theme", d.optionValue)}
                    >
                        {themes.map(([k, l]) => (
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
    { id: "macros", label: "navMacros", Icon: MacroIcon, Page: MacrosPage },
    { id: "system", label: "navSystem", Icon: SlidersIcon, Page: SystemPage },
];

export default function App({ onThemeChange }) {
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
        { kind: "eraser", keys: [], mode: "hold", mouse: "left", macroId: "" },
        { kind: "barrel", keys: [], mode: "hold", mouse: "left", macroId: "" },
        { kind: "mouse", keys: [], mode: "tap", mouse: "right", macroId: "" },
    ]);
    const [selectedMacroId, setSelectedMacroId] = useState(null);
    const [draftMacros, setDraftMacros] = useState(null);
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
    const [monitors, setMonitors] = useState([]);
    const [appliedSessionSig, setAppliedSessionSig] = useState("");
    // Tracks the last auto-save key loaded or flushed so topology-only
    // updates and immediate flushes never re-arm the 400 ms save timer.
    const lastSavedAutoSaveKeyRef = useRef(null);
    const autoSaveTimerRef = useRef(null);
    const latestRef = useRef({ settings: null, slots, draftCurve });
    latestRef.current = { settings, slots, draftCurve };
    // The last persisted run_as_admin, so the UAC relaunch only happens on
    // the off→on transition.
    const prevRunAsAdminRef = useRef(false);

    const lang = resolveLanguage(settings?.language ?? "system", systemChinese);
    const t = useMemo(() => translator(lang), [lang]);

    useEffect(() => {
        document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    }, [lang]);

    const themePref = settings ? (settings.theme ?? "system") : null;
    useEffect(() => {
        if (!themePref) return;
        onThemeChange?.(themePref);
        invoke("set_window_theme", { theme: themePref }).catch(() => {});
    }, [themePref, onThemeChange]);

    const refreshMonitors = useCallback(async () => {
        try {
            const list = await invoke("list_monitors");
            if (Array.isArray(list)) setMonitors(list);
        } catch {}
    }, []);
    useEffect(() => {
        (async () => {
            try { setSystemChinese(await invoke("system_language_is_chinese")); } catch {}
            const s = await invoke("get_settings");
            prevRunAsAdminRef.current = !!s.run_as_admin;
            let loadedMacros = Array.isArray(s.macros) ? s.macros.map(normalizeMacroDef) : [];
            const rawButtons = [s.bindings.button_0, s.bindings.button_1, s.bindings.button_2];
            const loadedSlots = rawButtons.map((b) => {
                // Migrate legacy inline macro steps into the reusable macros list.
                if (b && b.kind === "macro" && !b.macro_id && Array.isArray(b.steps) && b.steps.length > 0) {
                    const migratedId = createMacroId();
                    loadedMacros = [
                        ...loadedMacros,
                        {
                            id: migratedId,
                            name: `Macro ${loadedMacros.length + 1}`,
                            steps: b.steps.slice(0, MAX_MACRO_STEPS).map(normalizeMacroStep),
                        },
                    ];
                    return {
                        kind: "macro",
                        keys: [],
                        mode: "hold",
                        mouse: "left",
                        macroId: migratedId,
                    };
                }
                return bindingToState(b);
            });
            const loadedSettings = { ...s, macros: loadedMacros };
            lastSavedAutoSaveKeyRef.current = computeAutoSaveKey(loadedSettings, loadedSlots);
            setAppliedSessionSig(sessionParamsSignature(loadedSettings));
            setSettings(loadedSettings);
            setSlots(loadedSlots);
            setSelectedMacroId(loadedMacros[0]?.id ?? null);
            setDraftMacros(null);
            setDraftCurve(normalizeCurve(s.pressure_curve));
            try { setElevated(await invoke("is_elevated")); } catch {}
            try { setStatus(await invoke("get_status")); } catch {}
            try { setVddInstalled(await invoke("is_vdd_installed")); } catch {}
            try { setVmultiInstalled(await invoke("is_vmulti_installed")); } catch {}
            try { setVmultiOther((await invoke("vmulti_other_driver")) ?? ""); } catch {}
            await refreshMonitors();
        })();
        const unlistenP = listen("service-state", (ev) => setStatus(ev.payload));
        const unlistenSettingsP = listen("settings-changed", (ev) => {
            const incoming = ev.payload;
            if (!incoming) return;
            setSettings((prev) => {
                if (!prev) return incoming;
                if (prev.topology === incoming.topology) return prev;
                return { ...prev, topology: incoming.topology };
            });
        });
        return () => {
            unlistenP.then((fn) => fn()).catch(() => {});
            unlistenSettingsP.then((fn) => fn()).catch(() => {});
        };
    }, [refreshMonitors]);

    useEffect(() => {
        if (page === "display" || page === "home") {
            refreshMonitors();
        }
    }, [page, status.state, refreshMonitors]);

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

    const autoSaveKey = useMemo(() => computeAutoSaveKey(settings, slots), [settings, slots]);

    // Persist non-topology settings and button bindings. Used by the debounced
    // auto-save, instant disable_touch toggles, and Reconnect/Resume flushes.
    const persistSettings = useCallback(async (settingsOverride = null) => {
        const curSettings = settingsOverride ?? latestRef.current.settings;
        const curSlots = latestRef.current.slots;
        const curDraftCurve = latestRef.current.draftCurve;
        if (!curSettings) return false;
        if (autoSaveTimerRef.current) {
            clearTimeout(autoSaveTimerRef.current);
            autoSaveTimerRef.current = null;
        }
        lastSavedAutoSaveKeyRef.current = computeAutoSaveKey(curSettings, curSlots);
        const next = {
            ...curSettings,
            macros: (curSettings.macros ?? []).map(serializeMacroDef),
            bindings: {
                button_0: stateToBinding(curSlots[0]),
                button_1: stateToBinding(curSlots[1]),
                button_2: stateToBinding(curSlots[2]),
            },
        };
        setSaveMsg({ key: "saving" });
        try {
            await invoke("save_settings", { new: next });
            if (!curvesEqual(curDraftCurve, normalizeCurve(next.pressure_curve))) {
                invoke("preview_pressure_curve", { curve: curDraftCurve }).catch(() => {});
            }
            setSaveMsg({ key: "saved" });
            const wasOn = prevRunAsAdminRef.current;
            prevRunAsAdminRef.current = !!next.run_as_admin;
            if (next.run_as_admin && !wasOn) {
                try {
                    if (!(await invoke("is_elevated"))) {
                        setSaveMsg({ key: "relaunching" });
                        await invoke("relaunch_as_admin");
                    }
                } catch (e) {
                    setSaveMsg({ key: "saveFailed", error: String(e) });
                }
            }
            return true;
        } catch (e) {
            setSaveMsg({ key: "saveFailed", error: String(e) });
            return false;
        }
    }, []);

    // Persist discrete SystemPage changes immediately and roll back the
    // field if save_settings fails (e.g. a declined UAC prompt).
    const updateSystemSetting = useCallback(async (key, value) => {
        const cur = latestRef.current.settings;
        if (!cur || cur[key] === value) return;
        const prevValue = cur[key];
        const next = { ...cur, [key]: value };
        const attemptedKey = computeAutoSaveKey(next, latestRef.current.slots);
        setSettings((prev) => (prev ? { ...prev, [key]: value } : prev));
        const ok = await persistSettings(next);
        if (!ok) {
            setSettings((prev) => {
                if (!prev || prev[key] !== value) return prev;
                const reverted = { ...prev, [key]: prevValue };
                // Only advance the ref if nothing else changed mid-flight;
                // otherwise let the auto-save effect flush those edits.
                if (computeAutoSaveKey(prev, latestRef.current.slots) === attemptedKey) {
                    lastSavedAutoSaveKeyRef.current = computeAutoSaveKey(
                        reverted,
                        latestRef.current.slots,
                    );
                }
                return reverted;
            });
        }
    }, [persistSettings]);

    // Switch Extend / Duplicate / Pen only live via the dedicated command so
    // topology changes never collide with debounced settings writes or Win+P sync.
    const onSelectTopology = useCallback(async (mode) => {
        const cur = latestRef.current.settings;
        if (!cur || cur.topology === mode) return;
        const prevMode = cur.topology;
        setSettings((prev) => (prev ? { ...prev, topology: mode } : prev));
        setSaveMsg({ key: "saving" });
        try {
            await invoke("set_topology", { mode });
            setSaveMsg({ key: "saved" });
        } catch (e) {
            setSettings((prev) =>
                prev && prev.topology === mode ? { ...prev, topology: prevMode } : prev,
            );
            setSaveMsg({ key: "saveFailed", error: String(e) });
        }
    }, []);

    // Flush Disable touch immediately so palm-rejection toggles without the 400 ms delay.
    const onToggleDisableTouch = useCallback((checked) => {
        const cur = latestRef.current.settings;
        if (!cur || cur.disable_touch === checked) return;
        const next = { ...cur, disable_touch: checked };
        setSettings(next);
        persistSettings(next);
    }, [persistSettings]);

    useEffect(() => {
        if (!autoSaveKey) return;
        if (lastSavedAutoSaveKeyRef.current === null) {
            lastSavedAutoSaveKeyRef.current = autoSaveKey;
            return;
        }
        if (autoSaveKey === lastSavedAutoSaveKeyRef.current) return;
        autoSaveTimerRef.current = setTimeout(() => {
            autoSaveTimerRef.current = null;
            persistSettings();
        }, 400);
        return () => {
            if (autoSaveTimerRef.current) {
                clearTimeout(autoSaveTimerRef.current);
                autoSaveTimerRef.current = null;
            }
        };
    }, [autoSaveKey, persistSettings]);

    // Keep appliedSessionSig synced whenever we are not in an active session
    // (main.rs auto-restarts idle Listening sessions on save).
    useEffect(() => {
        if (!settings) return;
        if (phase(status) !== "connected") {
            setAppliedSessionSig(sessionParamsSignature(settings));
        }
    }, [settings, status]);

    useEffect(() => {
        if (saveMsg?.key === "saved") {
            const timer = setTimeout(() => setSaveMsg(null), 2500);
            return () => clearTimeout(timer);
        }
    }, [saveMsg]);

    // Pause / Resume. Resume flushes a pending save first so a setting
    // changed in the last 400 ms reaches the new session.
    const onToggle = useCallback(async () => {
        const cur = await invoke("get_status");
        if (cur.state === "stopped") {
            if (!(await persistSettings())) return;
            await invoke("start_service");
        } else {
            await invoke("stop_service");
        }
    }, [persistSettings]);

    // Save, then restart the service so the settings apply now.
    const onConnect = useCallback(async () => {
        if (!(await persistSettings())) return;
        const cur = await invoke("get_status");
        if (cur.state !== "stopped") await invoke("stop_service");
        await invoke("start_service");
        if (latestRef.current.settings) {
            setAppliedSessionSig(sessionParamsSignature(latestRef.current.settings));
        }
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
    const sessionDirty = ph === "connected"
        && sessionParamsSignature(settings) !== appliedSessionSig;
    const shortState = {
        connected: t("stateConnected"),
        waiting: t("stateWaiting"),
        preparing: t("statePreparing"),
        connecting: t("stateConnecting"),
        stopped: t("stateStopped"),
        error: t("stateError"),
    }[ph];

    const banners = (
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

    const macros = settings.macros ?? [];
    const setMacros = (updater) => {
        setSettings((prev) => {
            if (!prev) return prev;
            const cur = prev.macros ?? [];
            const next = typeof updater === "function" ? updater(cur) : updater;
            return { ...prev, macros: next };
        });
    };
    const openMacrosPage = (macroId) => {
        if (macroId) setSelectedMacroId(macroId);
        setPage("macros");
    };

    const ctx = {
        t, styles, status, settings, setSettings, monitors, slots, setSlots,
        macros, setMacros, draftMacros, setDraftMacros, selectedMacroId,
        setSelectedMacroId, openMacrosPage, draftCurve, setDraftCurve,
        lastError, elevated, onToggle, onConnect, onSelectTopology,
        onToggleDisableTouch, updateSystemSetting, previewPressureCurve,
        previewTiltSensitivity, banners,
    };
    const current = PAGES.find((p) => p.id === page) ?? PAGES[0];

    const showDirtyBar =
        sessionDirty && (page === "home" || page === "display" || page === "system");
    const isTransientSave = saveMsg?.key === "saving" || saveMsg?.key === "saved";
    const livePenFallback = ph === "connected"
        && !!status.pen
        && !status.pen.toLowerCase().includes("vmulti");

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
                <div className={styles.railFooter}>
                    <div className={styles.railStatusRow} title={shortState}>
                        <span className={styles.railStatusIcon}>
                            <span className={styles.dot} style={{ backgroundColor: PHASE_COLOR[ph] }} />
                        </span>
                        <span className={styles.railStatusText}>{shortState}</span>
                    </div>
                    {vddInstalled && (
                        <div className={styles.railStatusRow} title={t("vddOk")}>
                            <span className={styles.railStatusIcon}><CheckIcon /></span>
                            <span className={styles.railStatusText}>{t("vddOk")}</span>
                        </div>
                    )}
                    {(vmultiInstalled || livePenFallback) && (
                        <div
                            className={styles.railStatusRow}
                            title={livePenFallback ? t("penVia", { pen: status.pen }) : t("penOk")}
                        >
                            <span className={styles.railStatusIcon}>
                                {livePenFallback ? (
                                    <span
                                        className={styles.dot}
                                        style={{ backgroundColor: "var(--pf-phase-waiting)" }}
                                    />
                                ) : (
                                    <CheckIcon />
                                )}
                            </span>
                            <span className={styles.railStatusText}>
                                {livePenFallback ? status.pen : t("penOk")}
                            </span>
                        </div>
                    )}
                </div>
            </nav>
            <div className={styles.mainWrap}>
                <main className={mergeClasses(styles.main, showDirtyBar && styles.mainWithDirtyBar)}>
                    <div className={styles.pageHeader}>
                        <h1 className={styles.pageTitle}>{t(current.label)}</h1>
                        {isTransientSave && (
                            <span role="status" aria-live="polite" className={styles.saveStatus}>
                                {saveMsg.key === "saved" && <CheckIcon size={12} />}
                                {t(saveMsg.key)}
                            </span>
                        )}
                    </div>
                    {saveMsg?.key === "saveFailed" && (
                        <div
                            role="alert"
                            className={mergeClasses(styles.saveAlertBar, styles.saveAlertError)}
                        >
                            <span className={styles.wrap} style={{ flex: 1 }}>
                                {t("saveFailed", { error: saveMsg.error })}
                            </span>
                            <Button
                                appearance="subtle"
                                size="small"
                                icon={<DismissIcon />}
                                aria-label={t("shortcutClose")}
                                onClick={() => setSaveMsg(null)}
                            />
                        </div>
                    )}
                    {saveMsg?.key === "relaunching" && (
                        <div
                            role="status"
                            aria-live="polite"
                            className={mergeClasses(styles.saveAlertBar, styles.saveAlertInfo)}
                        >
                            <Spinner size="extra-tiny" />
                            <span>{t("relaunching")}</span>
                        </div>
                    )}
                    <current.Page ctx={ctx} />
                </main>
                {showDirtyBar && (
                    <div role="status" aria-live="polite" className={styles.dirtyBar}>
                        <span className={styles.dirtyBarIcon} aria-hidden="true">
                            <InfoGlyph />
                        </span>
                        <span className={styles.dirtyBarText}>{t("sessionDirtyBanner")}</span>
                        <Button appearance="primary" onClick={onConnect}>
                            {t("applyAndReconnect")}
                        </Button>
                    </div>
                )}
            </div>
        </div>
    );
}
