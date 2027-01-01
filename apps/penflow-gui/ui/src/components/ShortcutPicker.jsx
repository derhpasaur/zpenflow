import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
    Button,
    Input,
    Dropdown,
    Option,
    Dialog,
    DialogSurface,
    mergeClasses,
} from "@fluentui/react-components";
import { CheckIcon, DismissIcon, SearchIcon } from "../components/Icons.jsx";
import {
    MODIFIER_ITEMS,
    MODIFIER_TOKENS,
    MOD_ORDER,
    LEGACY_MOD_TO_LEFT,
    KEY_GROUPS,
    eventToPenflowKey,
} from "../lib/helpers.js";

function ShortcutRecordButton({ onCapture, onCapturingChange, onLiveKeysChange, onEscapeCancel, t, styles }) {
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

    useEffect(
        () => () => {
            onLiveKeysChange?.([]);
            onCapturingChange?.(false);
        },
        [onCapturingChange, onLiveKeysChange],
    );

    const start = () => {
        pressedCodesRef.current.clear();
        heldModsRef.current.clear();
        onLiveKeysChange?.([]);
        setCapturingState(true);
    };

    const orderedHeldMods = (modSet) => MODIFIER_TOKENS.filter((tok) => modSet.has(tok));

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

function ShortcutPickerDialogContent({
    orderedDisplayTokens,
    selectedMods,
    selectedKeys,
    toggleModifier,
    toggleKey,
    onChange,
    onClose,
    onRecordingChange,
    onEscapeCancel,
    t,
    styles,
}) {
    const [query, setQuery] = useState("");
    const [activeCat, setActiveCat] = useState("all");
    const [isRecording, setIsRecording] = useState(false);
    const [liveKeys, setLiveKeys] = useState([]);

    const handleCapturingChange = useCallback(
        (active) => {
            onRecordingChange(active);
            setIsRecording(active);
            if (!active) setLiveKeys([]);
        },
        [onRecordingChange],
    );

    const categoryOptions = useMemo(
        () => [
            { id: "all", label: t("keyCatAll") },
            ...KEY_GROUPS.map((g) => ({ id: g.id, label: t(g.labelKey) })),
        ],
        [t],
    );
    const activeCatLabel = (categoryOptions.find((c) => c.id === activeCat) ?? categoryOptions[0]).label;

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

    const headerSummary = isRecording ? (
        liveKeys.length > 0 ? (
            <>
                {liveKeys.map((tok, i) => (
                    <React.Fragment key={tok}>
                        {i > 0 && <span className={styles.shortcutPlaceholder}>+</span>}
                        <span className={mergeClasses(styles.keycap, styles.keycapLive)}>{tok}</span>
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
                        <span className={styles.keycapDismissIcon}>
                            <DismissIcon size={10} />
                        </span>
                    </button>
                </React.Fragment>
            );
        })
    );

    return (
        <>
            <div className={styles.overlayHeader}>
                <div className={styles.overlayHeaderSummary}>{headerSummary}</div>
                <div className={styles.rowControl}>
                    {orderedDisplayTokens.length > 0 && !isRecording && (
                        <Button
                            appearance="subtle"
                            size="small"
                            className={styles.shortcutClearBtn}
                            onClick={() => onChange([])}
                        >
                            {t("clear")}
                        </Button>
                    )}
                    <ShortcutRecordButton
                        onCapture={onChange}
                        onCapturingChange={handleCapturingChange}
                        onLiveKeysChange={setLiveKeys}
                        onEscapeCancel={onEscapeCancel}
                        t={t}
                        styles={styles}
                    />
                    <Button
                        appearance="subtle"
                        size="small"
                        icon={<CheckIcon size={14} stroke="currentColor" />}
                        aria-label={t("shortcutClose")}
                        onClick={onClose}
                    />
                </div>
            </div>

            <div className={styles.overlayBody}>
                <div className={styles.overlayRowStack}>
                    <div className={styles.shortcutFilterRow}>
                        <Input
                            className={styles.shortcutSearchInput}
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
                                <Option key={c.id} value={c.id}>
                                    {c.label}
                                </Option>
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
                                                    <span className={styles.keyOptionToken}>
                                                        {item.label}
                                                    </span>
                                                    {item.desc && (
                                                        <span className={styles.keyOptionDesc}>
                                                            {item.desc}
                                                        </span>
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
                                    className={mergeClasses(styles.modToggle, active && styles.modToggleOn)}
                                    onClick={() => toggleModifier(m.token)}
                                >
                                    {m.label}
                                </button>
                            );
                        })}
                    </div>
                </div>
            </div>
        </>
    );
}

export function ShortcutPickerButton({ keys = [], onChange, open, onOpenChange, t, styles }) {
    const [internalOpen, setInternalOpen] = useState(false);
    const isRecordingRef = useRef(false);
    const escapeHandledRef = useRef(false);
    const escapeTimerRef = useRef(null);

    const isControlled = open !== undefined;
    const isOpen = isControlled ? open : internalOpen;

    useEffect(
        () => () => {
            if (escapeTimerRef.current !== null) {
                clearTimeout(escapeTimerRef.current);
                escapeTimerRef.current = null;
            }
        },
        [],
    );

    const setIsOpen = useCallback(
        (next) => {
            if (!next) isRecordingRef.current = false;
            if (!isControlled) setInternalOpen(next);
            onOpenChange?.(next);
        },
        [isControlled, onOpenChange],
    );

    const handleRecordingChange = useCallback((active) => {
        isRecordingRef.current = active;
    }, []);

    const handleRecordEscape = useCallback(() => {
        escapeHandledRef.current = true;
        if (escapeTimerRef.current !== null) {
            clearTimeout(escapeTimerRef.current);
        }
        escapeTimerRef.current = setTimeout(() => {
            escapeTimerRef.current = null;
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

    const selectedKeys = useMemo(() => {
        const seen = new Set();
        const out = [];
        for (const k of keys) {
            if (!MOD_ORDER.includes(k) && !seen.has(k)) {
                seen.add(k);
                out.push(k);
            }
        }
        return out;
    }, [keys]);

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

    const orderedDisplayTokens = [...MODIFIER_TOKENS.filter((tok) => selectedMods.has(tok)), ...selectedKeys];

    const triggerSummary =
        orderedDisplayTokens.length === 0 ? (
            <span className={styles.shortcutPlaceholder}>{t("setKey")}</span>
        ) : (
            <span>{orderedDisplayTokens.join(" + ")}</span>
        );

    return (
        <div className={styles.shortcutInlineWrap}>
            <button
                type="button"
                className={mergeClasses(styles.shortcutTriggerBtn, isOpen && styles.keyCaptureActive)}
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
                    {isOpen && (
                        <ShortcutPickerDialogContent
                            orderedDisplayTokens={orderedDisplayTokens}
                            selectedMods={selectedMods}
                            selectedKeys={selectedKeys}
                            toggleModifier={toggleModifier}
                            toggleKey={toggleKey}
                            onChange={onChange}
                            onClose={() => setIsOpen(false)}
                            onRecordingChange={handleRecordingChange}
                            onEscapeCancel={handleRecordEscape}
                            t={t}
                            styles={styles}
                        />
                    )}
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
