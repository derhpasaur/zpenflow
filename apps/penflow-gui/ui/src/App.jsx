import { useEffect, useLayoutEffect, useState, useCallback, useRef, useMemo } from "react";
import {
    Button,
    Text,
    MessageBar,
    MessageBarBody,
    MessageBarTitle,
    MessageBarActions,
    Spinner,
    mergeClasses,
} from "@fluentui/react-components";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { resolveLanguage, translator } from "./lib/i18n.js";
import { DEFAULT_PRESSURE_CURVE, normalizeCurve, curvesEqual } from "./lib/pressureCurve.js";
import { useStyles } from "./styles/appStyles.js";
import {
    TabletIcon,
    MonitorIcon,
    PenIcon,
    MacroIcon,
    SlidersIcon,
    CheckIcon,
    DismissIcon,
    InfoGlyph,
} from "./components/Icons.jsx";
import {
    PHASE_COLOR,
    phase,
    normalizeGpuName,
    rebaseSessionSigForTopology,
    DEFAULT_SLOTS,
    MAX_MACRO_STEPS,
    normalizeMacroStep,
    createMacroId,
    normalizeMacroDef,
    serializeMacroDef,
    cloneMacroDef,
    bindingToState,
    stateToBinding,
    sessionParamsSignature,
    computeAutoSaveKey,
} from "./lib/helpers.js";
import { HomePage } from "./pages/HomePage.jsx";
import { DisplayPage } from "./pages/DisplayPage.jsx";
import { PenPage } from "./pages/PenPage.jsx";
import { MacrosPage } from "./pages/MacrosPage.jsx";
import { SystemPage } from "./pages/SystemPage.jsx";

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
    const [loadError, setLoadError] = useState("");
    const [loadAttempt, setLoadAttempt] = useState(0);
    const [systemChinese, setSystemChinese] = useState(() =>
        (navigator.language || "").toLowerCase().startsWith("zh"),
    );
    const [slots, setSlots] = useState(() => DEFAULT_SLOTS.map((s) => ({ ...s, keys: [...s.keys] })));
    const [selectedMacroId, setSelectedMacroId] = useState(null);
    const [draftMacros, setDraftMacros] = useState(null);
    const [draftCurve, setDraftCurve] = useState(() => ({ ...DEFAULT_PRESSURE_CURVE }));
    const [saveMsg, setSaveMsg] = useState(null);
    const [reconnecting, setReconnecting] = useState(false);
    const [toggling, setToggling] = useState(false);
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
    const [gpuAdapters, setGpuAdapters] = useState([]);

    // Persistence & concurrency refs.
    const lastSavedAutoSaveKeyRef = useRef(null);
    const inFlightSaveKeyRef = useRef(null);
    const saveSeqRef = useRef(0);
    const lastCommittedSeqRef = useRef(0);
    const lastPersistedSessionSigRef = useRef("");
    const lastPersistedVddGpuRef = useRef(null);
    const appliedVddGpuRef = useRef(null);
    const confirmedTopologyRef = useRef(null);
    const reconnectingRef = useRef(false);
    const togglingRef = useRef(false);
    const mainRef = useRef(null);
    const autoSaveTimerRef = useRef(null);
    const latestRef = useRef({ settings: null, slots, draftCurve });
    useLayoutEffect(() => {
        latestRef.current = { settings, slots, draftCurve };
    }, [settings, slots, draftCurve]);
    const prevPhaseRef = useRef("stopped");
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

    const applyStatus = useCallback((next) => {
        if (!next) return;
        const prevPh = prevPhaseRef.current;
        const nextPh = phase(next);
        prevPhaseRef.current = nextPh;
        setStatus(next);
        if (next.state === "error") {
            setLastError(next.message ?? "");
        } else if (next.state === "connected" || next.state === "stopped") {
            setLastError("");
        }
        if (prevPh !== "connected" && nextPh === "connected") {
            // Stamp from the last persisted signature (not unsaved edits in latestRef)
            // so edits made within the 400 ms debounce window still show the dirty bar.
            const persistedSig = lastPersistedSessionSigRef.current;
            appliedVddGpuRef.current = lastPersistedVddGpuRef.current;
            if (persistedSig) {
                setAppliedSessionSig(persistedSig);
            }
        }
    }, []);

    // Backend event subscriptions.
    useEffect(() => {
        let alive = true;
        const unlistenP = listen("service-state", (ev) => {
            if (alive) applyStatus(ev.payload);
        });
        const unlistenSettingsP = listen("settings-changed", (ev) => {
            if (!alive) return;
            const incoming = ev.payload;
            if (!incoming) return;
            if (incoming.topology) {
                confirmedTopologyRef.current = incoming.topology;
                lastPersistedSessionSigRef.current = rebaseSessionSigForTopology(
                    lastPersistedSessionSigRef.current,
                    incoming.topology,
                    lastPersistedVddGpuRef.current,
                );
                setAppliedSessionSig((prev) =>
                    rebaseSessionSigForTopology(prev, incoming.topology, appliedVddGpuRef.current),
                );
            }
            setSettings((prev) => {
                // Ignore events arriving before get_settings normalizes state.
                if (!prev) return prev;
                if (prev.topology === incoming.topology) return prev;
                return { ...prev, topology: incoming.topology };
            });
        });
        return () => {
            alive = false;
            unlistenP.then((fn) => fn()).catch(() => {});
            unlistenSettingsP.then((fn) => fn()).catch(() => {});
        };
    }, [applyStatus]);

    // Initial settings & environment load (cancelled safely under StrictMode).
    useEffect(() => {
        let alive = true;
        (async () => {
            try {
                const isZh = await invoke("system_language_is_chinese");
                if (alive) setSystemChinese(isZh);
            } catch {
                /* ignore */
            }

            let s;
            try {
                s = await invoke("get_settings");
            } catch (e) {
                if (alive) setLoadError(String(e));
                return;
            }
            if (!alive) return;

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
            const loadedGpu = normalizeGpuName(loadedSettings.vdd_gpu);
            const loadedSig = sessionParamsSignature(loadedSettings);
            lastSavedAutoSaveKeyRef.current = computeAutoSaveKey(loadedSettings, loadedSlots);
            lastPersistedVddGpuRef.current = loadedGpu;
            appliedVddGpuRef.current = loadedGpu;
            lastPersistedSessionSigRef.current = loadedSig;
            confirmedTopologyRef.current = loadedSettings.topology ?? "extend";
            setLoadError("");
            setAppliedSessionSig(loadedSig);
            setSettings(loadedSettings);
            setSlots(loadedSlots);
            setSelectedMacroId(loadedMacros[0]?.id ?? null);
            setDraftMacros(null);
            setDraftCurve(normalizeCurve(s.pressure_curve));

            try {
                const v = await invoke("is_elevated");
                if (alive) setElevated(v);
            } catch {
                /* ignore */
            }
            try {
                const v = await invoke("get_status");
                if (alive) applyStatus(v);
            } catch {
                /* ignore */
            }
            try {
                const v = await invoke("is_vdd_installed");
                if (alive) setVddInstalled(v);
            } catch {
                /* ignore */
            }
            try {
                const v = await invoke("is_vmulti_installed");
                if (alive) setVmultiInstalled(v);
            } catch {
                /* ignore */
            }
            try {
                const v = await invoke("vmulti_other_driver");
                if (alive) setVmultiOther(v ?? "");
            } catch {
                /* ignore */
            }
        })();
        return () => {
            alive = false;
        };
    }, [applyStatus, loadAttempt]);

    useEffect(() => {
        if (page !== "display" && page !== "home") return;
        let active = true;
        invoke("list_monitors")
            .then((list) => {
                if (active && Array.isArray(list)) setMonitors(list);
            })
            .catch(() => {});
        return () => {
            active = false;
        };
    }, [page, status.state]);

    useEffect(() => {
        if (page !== "system") return;
        let active = true;
        invoke("list_gpu_adapters")
            .then((list) => {
                if (active && Array.isArray(list)) setGpuAdapters(list);
            })
            .catch(() => {});
        return () => {
            active = false;
        };
    }, [page]);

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
    // auto-save, instant toggles, explicit Save/Apply buttons, and Reconnect/Resume.
    const persistSettings = useCallback(async (settingsOverride = null, slotsOverride = null) => {
        const curSettings = settingsOverride ?? latestRef.current.settings;
        const curSlots = slotsOverride ?? latestRef.current.slots;
        if (!curSettings) return false;
        if (autoSaveTimerRef.current) {
            clearTimeout(autoSaveTimerRef.current);
            autoSaveTimerRef.current = null;
        }
        const savedKey = computeAutoSaveKey(curSettings, curSlots);
        const seq = ++saveSeqRef.current;
        inFlightSaveKeyRef.current = savedKey;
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
            if (seq > lastCommittedSeqRef.current) {
                lastCommittedSeqRef.current = seq;
                lastSavedAutoSaveKeyRef.current = savedKey;
                const persistedSig = sessionParamsSignature(next);
                const persistedGpu = normalizeGpuName(next.vdd_gpu);
                lastPersistedSessionSigRef.current = persistedSig;
                lastPersistedVddGpuRef.current = persistedGpu;
                if (prevPhaseRef.current !== "connected") {
                    appliedVddGpuRef.current = persistedGpu;
                    setAppliedSessionSig(persistedSig);
                }
            }
            const curDraftCurve = latestRef.current.draftCurve;
            if (!curvesEqual(curDraftCurve, normalizeCurve(next.pressure_curve))) {
                invoke("preview_pressure_curve", { curve: curDraftCurve }).catch(() => {});
            }
            const wasOn = prevRunAsAdminRef.current;
            prevRunAsAdminRef.current = !!next.run_as_admin;
            if (seq === saveSeqRef.current) {
                setSaveMsg({ key: "saved" });
            }
            if (next.run_as_admin && !wasOn) {
                try {
                    if (!(await invoke("is_elevated"))) {
                        if (seq === saveSeqRef.current) setSaveMsg({ key: "relaunching" });
                        await invoke("relaunch_as_admin");
                    }
                } catch (e) {
                    if (seq === saveSeqRef.current) {
                        setSaveMsg({ key: "saveFailed", error: String(e) });
                    }
                }
            }
            return true;
        } catch (e) {
            if (seq === saveSeqRef.current) {
                setSaveMsg({ key: "saveFailed", error: String(e) });
            }
            return false;
        } finally {
            if (seq === saveSeqRef.current) {
                inFlightSaveKeyRef.current = null;
            }
        }
    }, []);

    // Persist discrete setting toggles immediately and roll back the field if
    // save_settings fails (e.g. a declined UAC prompt or failed OS sync).
    const updateSystemSetting = useCallback(
        async (key, value) => {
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
        },
        [persistSettings],
    );

    // Switch Extend / Duplicate / Pen only live via the dedicated command so
    // topology changes never collide with debounced settings writes or Win+P sync.
    const onSelectTopology = useCallback(async (mode) => {
        const cur = latestRef.current.settings;
        if (!cur) return;
        if (cur.topology === mode && confirmedTopologyRef.current === mode) return;
        const prevMode = confirmedTopologyRef.current ?? cur.topology;
        const seq = ++saveSeqRef.current;
        setSettings((prev) => (prev && prev.topology !== mode ? { ...prev, topology: mode } : prev));
        setAppliedSessionSig((prev) => rebaseSessionSigForTopology(prev, mode, appliedVddGpuRef.current));
        setSaveMsg({ key: "saving" });
        try {
            await invoke("set_topology", { mode });
            confirmedTopologyRef.current = mode;
            lastPersistedSessionSigRef.current = rebaseSessionSigForTopology(
                lastPersistedSessionSigRef.current,
                mode,
                lastPersistedVddGpuRef.current,
            );
            if (seq === saveSeqRef.current) setSaveMsg({ key: "saved" });
        } catch (e) {
            setSettings((prev) => (prev && prev.topology === mode ? { ...prev, topology: prevMode } : prev));
            setAppliedSessionSig((prev) =>
                rebaseSessionSigForTopology(prev, prevMode, appliedVddGpuRef.current),
            );
            if (seq === saveSeqRef.current) {
                setSaveMsg({ key: "saveFailed", error: String(e) });
            }
        }
    }, []);

    // Flush Disable touch immediately (and roll back on failure) so palm-rejection
    // toggles without the 400 ms auto-save delay.
    const onToggleDisableTouch = useCallback(
        (checked) => updateSystemSetting("disable_touch", checked),
        [updateSystemSetting],
    );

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

    // Explicit "Apply" in PenPage flushes immediately instead of waiting 400 ms.
    const commitPressureCurve = useCallback(
        (nextCurve) => {
            const cur = latestRef.current.settings;
            if (!cur) return;
            previewPressureCurve(nextCurve);
            setDraftCurve(nextCurve);
            const nextSettings = { ...cur, pressure_curve: nextCurve };
            setSettings((prev) => (prev ? { ...prev, pressure_curve: nextCurve } : prev));
            persistSettings(nextSettings);
        },
        [persistSettings, previewPressureCurve],
    );

    // Explicit "Save" in MacrosPage updates macros + unassigns deleted macro
    // bindings atomically and flushes immediately.
    const commitMacros = useCallback(
        (workingList) => {
            const curSettings = latestRef.current.settings;
            const curSlots = latestRef.current.slots;
            if (!curSettings) return;
            const committed = workingList.map(cloneMacroDef);
            const committedIds = new Set(committed.map((m) => m.id));
            const nextSlots = curSlots.map((sl) =>
                sl.kind === "macro" && sl.macroId && !committedIds.has(sl.macroId)
                    ? { ...sl, kind: "none", macroId: "" }
                    : sl,
            );
            const slotsChanged = nextSlots.some((sl, i) => sl !== curSlots[i]);
            const finalSlots = slotsChanged ? nextSlots : curSlots;
            const nextSettings = { ...curSettings, macros: committed };
            setSettings((prev) => (prev ? { ...prev, macros: committed } : prev));
            if (slotsChanged) setSlots(finalSlots);
            setDraftMacros(null);
            persistSettings(nextSettings, finalSlots);
        },
        [persistSettings],
    );

    useEffect(() => {
        if (!autoSaveKey) return;
        if (lastSavedAutoSaveKeyRef.current === null) {
            lastSavedAutoSaveKeyRef.current = autoSaveKey;
            return;
        }
        if (autoSaveKey === lastSavedAutoSaveKeyRef.current) return;
        if (autoSaveKey === inFlightSaveKeyRef.current) return;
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

    useEffect(() => {
        if (saveMsg?.key === "saved") {
            const timer = setTimeout(() => setSaveMsg(null), 2500);
            return () => clearTimeout(timer);
        }
        if (saveMsg?.key === "saveFailed") {
            mainRef.current?.scrollTo({ top: 0, behavior: "smooth" });
        }
    }, [saveMsg]);

    // Pause / Resume. Resume flushes a pending save first if anything changed
    // in the last 400 ms so the new session picks it up.
    const onToggle = useCallback(async () => {
        if (togglingRef.current || reconnectingRef.current) return;
        togglingRef.current = true;
        setToggling(true);
        try {
            const cur = await invoke("get_status");
            if (cur.state === "stopped") {
                const curSettings = latestRef.current.settings;
                const curSlots = latestRef.current.slots;
                const needsSave =
                    curSettings &&
                    computeAutoSaveKey(curSettings, curSlots) !== lastSavedAutoSaveKeyRef.current;
                if (needsSave && !(await persistSettings())) return;
                await invoke("start_service");
            } else {
                await invoke("stop_service");
            }
        } catch (e) {
            setLastError(String(e));
        } finally {
            togglingRef.current = false;
            setToggling(false);
        }
    }, [persistSettings]);

    // Save if dirty, then restart the service so the settings apply now.
    const onConnect = useCallback(async () => {
        if (reconnectingRef.current || togglingRef.current) return;
        reconnectingRef.current = true;
        setReconnecting(true);
        try {
            const curSettings = latestRef.current.settings;
            const curSlots = latestRef.current.slots;
            if (!curSettings) return;
            const needsSave = computeAutoSaveKey(curSettings, curSlots) !== lastSavedAutoSaveKeyRef.current;
            if (needsSave && !(await persistSettings())) return;
            const targetSig = sessionParamsSignature(latestRef.current.settings);
            const cur = await invoke("get_status");
            if (cur.state !== "stopped") await invoke("stop_service");
            await invoke("start_service");
            appliedVddGpuRef.current = normalizeGpuName(latestRef.current.settings?.vdd_gpu);
            if (targetSig) {
                setAppliedSessionSig(targetSig);
            }
        } catch (e) {
            setSaveMsg({ key: "saveFailed", error: String(e) });
        } finally {
            reconnectingRef.current = false;
            setReconnecting(false);
        }
    }, [persistSettings]);

    if (!settings) {
        return (
            <div className={styles.loadingWrap}>
                {loadError ? (
                    <MessageBar intent="error">
                        <MessageBarBody>
                            <MessageBarTitle>{t("errorTitle")}</MessageBarTitle>
                            <span className={styles.wrap}>{t("loadFailed", { error: loadError })}</span>
                        </MessageBarBody>
                        <MessageBarActions>
                            <Button
                                appearance="primary"
                                onClick={() => {
                                    setLoadError("");
                                    setLoadAttempt((n) => n + 1);
                                }}
                            >
                                {t("retry")}
                            </Button>
                        </MessageBarActions>
                    </MessageBar>
                ) : (
                    <Text>{t("loading")}</Text>
                )}
            </div>
        );
    }

    const ph = phase(status);
    const sessionDirty = ph === "connected" && sessionParamsSignature(settings) !== appliedSessionSig;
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
                        <MessageBarTitle>
                            {vddInstallError ? t("vddFailed") : t("vddMissing")}
                        </MessageBarTitle>
                        <span className={styles.wrap}>{vddInstallError || t("vddMissingBody")}</span>
                    </MessageBarBody>
                    <MessageBarActions>
                        {vddInstalling ? (
                            <Spinner size="tiny" label={t("installing")} />
                        ) : (
                            <Button
                                appearance="primary"
                                onClick={() =>
                                    installDriver(
                                        "install_vdd",
                                        "is_vdd_installed",
                                        setVddInstalling,
                                        setVddInstallError,
                                        setVddInstalled,
                                    )
                                }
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
                            {vmultiInstallError
                                ? t("penFailed")
                                : vmultiOther
                                  ? t("penOther")
                                  : t("penMissing")}
                        </MessageBarTitle>
                        <span className={styles.wrap}>
                            {vmultiInstallError ||
                                (vmultiOther ? t("penOtherBody", { id: vmultiOther }) : t("penMissingBody"))}
                        </span>
                    </MessageBarBody>
                    <MessageBarActions>
                        {vmultiInstalling ? (
                            <Spinner size="tiny" label={t("installing")} />
                        ) : (
                            <Button
                                appearance="primary"
                                onClick={() =>
                                    installDriver(
                                        "install_vmulti",
                                        "is_vmulti_installed",
                                        setVmultiInstalling,
                                        setVmultiInstallError,
                                        setVmultiInstalled,
                                    )
                                }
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
    const openMacrosPage = (macroId) => {
        if (macroId) setSelectedMacroId(macroId);
        setPage("macros");
    };

    const ctx = {
        t,
        styles,
        status,
        settings,
        setSettings,
        monitors,
        gpuAdapters,
        slots,
        setSlots,
        macros,
        draftMacros,
        setDraftMacros,
        selectedMacroId,
        setSelectedMacroId,
        openMacrosPage,
        draftCurve,
        setDraftCurve,
        commitPressureCurve,
        commitMacros,
        lastError,
        elevated,
        reconnecting,
        toggling,
        onToggle,
        onConnect,
        onSelectTopology,
        onToggleDisableTouch,
        updateSystemSetting,
        previewPressureCurve,
        previewTiltSensitivity,
        banners,
    };
    const current = PAGES.find((p) => p.id === page) ?? PAGES[0];

    const showDirtyBar = sessionDirty && (page === "home" || page === "display" || page === "system");
    const isTransientSave = saveMsg?.key === "saving" || saveMsg?.key === "saved";
    const livePenFallback =
        ph === "connected" && !!status.pen && !status.pen.toLowerCase().includes("vmulti");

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
                            <span className={styles.railStatusIcon}>
                                <CheckIcon />
                            </span>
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
                <main
                    ref={mainRef}
                    className={mergeClasses(styles.main, showDirtyBar && styles.mainWithDirtyBar)}
                >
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
                            <span className={mergeClasses(styles.wrap, styles.flexGrow)}>
                                {t("saveFailed", { error: saveMsg.error })}
                            </span>
                            <Button
                                appearance="subtle"
                                size="small"
                                icon={<DismissIcon />}
                                aria-label={t("dismiss")}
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
                        <Button
                            appearance="primary"
                            icon={reconnecting ? <Spinner size="extra-tiny" /> : undefined}
                            disabled={reconnecting || toggling}
                            onClick={onConnect}
                        >
                            {t("applyAndReconnect")}
                        </Button>
                    </div>
                )}
            </div>
        </div>
    );
}
