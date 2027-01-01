import { useMemo, useState } from "react";
import { Button, Input, Dropdown, Option, SpinButton, mergeClasses } from "@fluentui/react-components";
import {
    BUTTON_SLOTS,
    MAX_MACRO_STEPS,
    mouseButtonOptions,
    numericSpinValue,
    splitKeySpecToKeys,
    createStepUid,
    createMacroId,
    cloneMacroDef,
    macrosEqual,
    macroListsEqual,
} from "../lib/helpers.js";
import { Segmented, Row } from "../components/Controls.jsx";
import { ShortcutPickerButton } from "../components/ShortcutPicker.jsx";

export function MacrosPage({ ctx }) {
    const {
        t,
        styles,
        macros,
        draftMacros,
        setDraftMacros,
        slots,
        selectedMacroId,
        setSelectedMacroId,
        commitMacros,
    } = ctx;
    const [openShortcut, setOpenShortcut] = useState(null);

    const savedList = macros;
    const savedById = useMemo(() => new Map(savedList.map((m) => [m.id, m])), [savedList]);
    const workingList = draftMacros ?? savedList;
    const isListDirty = draftMacros !== null && !macroListsEqual(draftMacros, savedList);

    const workingIds = useMemo(() => new Set(workingList.map((m) => m.id)), [workingList]);
    const deletedSavedMacros = useMemo(
        () => savedList.filter((m) => !workingIds.has(m.id)),
        [savedList, workingIds],
    );

    const activeId = workingList.some((m) => m.id === selectedMacroId)
        ? selectedMacroId
        : (workingList[0]?.id ?? null);
    const selectedMacro = workingList.find((m) => m.id === activeId) ?? null;

    const selectMacro = (id) => {
        setOpenShortcut(null);
        setSelectedMacroId(id);
    };

    const buttonLabels = BUTTON_SLOTS.map(({ labelKey }) => t(labelKey));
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
        mutateDraftList((list) => list.map((m) => (m.id === targetId ? updater(m) : m)));
    };

    const handleCreateMacro = () => {
        const id = createMacroId();
        const nextMacro = {
            id,
            name: t("macroDefaultName", { n: workingList.length + 1 }),
            steps: [],
        };
        mutateDraftList((list) => [...list, nextMacro]);
        selectMacro(id);
    };

    const handleDuplicateMacro = (macro) => {
        const id = createMacroId();
        const baseName = macro.name.trim() || t("macroUntitled");
        const copy = {
            id,
            name: `${baseName} (2)`,
            steps: macro.steps.map((st) => ({
                ...st,
                _uid: createStepUid(),
                ...(st.keys ? { keys: [...st.keys] } : {}),
            })),
        };
        mutateDraftList((list) => [...list, copy]);
        selectMacro(id);
    };

    const handleDeleteMacro = (macroId) => {
        const remaining = workingList.filter((m) => m.id !== macroId);
        mutateDraftList((list) => list.filter((m) => m.id !== macroId));
        if (activeId === macroId) {
            selectMacro(remaining[0]?.id ?? null);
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
        selectMacro(macro.id);
    };

    const handleSaveMacros = () => {
        if (!isListDirty) return;
        commitMacros(workingList);
    };

    const handleRevertMacros = () => {
        setDraftMacros(null);
        setOpenShortcut(null);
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
        const curStepId = steps[idx]?._uid;
        if ((op === "delay_ms" || op === "mouse_action") && curStepId) {
            setOpenShortcut((prev) => (prev?.stepId === curStepId ? null : prev));
        }
        updateSelectedMacro((m) => {
            const cur = m.steps[idx];
            const _uid = cur?._uid ?? createStepUid();
            let nextStep;
            if (op === "delay_ms") {
                nextStep = { _uid, kind: "delay_ms", ms: cur?.ms ?? 50 };
            } else if (op === "mouse_action") {
                const nextKind =
                    cur?.kind === "mouse_down" || cur?.kind === "mouse_up" ? cur.kind : "mouse_tap";
                nextStep = { _uid, kind: nextKind, button: cur?.button ?? "left" };
            } else {
                const nextKind = cur?.kind === "key_down" || cur?.kind === "key_up" ? cur.kind : "key_tap";
                const keys = Array.isArray(cur?.keys)
                    ? cur.keys
                    : cur?.key
                      ? splitKeySpecToKeys(cur.key)
                      : [];
                nextStep = { _uid, kind: nextKind, keys };
            }
            return { ...m, steps: m.steps.map((st, i) => (i === idx ? nextStep : st)) };
        });
    };

    const moveStep = (idx, dir) => {
        const target = idx + dir;
        if (target < 0 || target >= steps.length) return;
        updateSelectedMacro((m) => {
            if (target < 0 || target >= m.steps.length) return m;
            const next = [...m.steps];
            [next[idx], next[target]] = [next[target], next[idx]];
            return { ...m, steps: next };
        });
    };

    const removeStep = (idx) => {
        const removedId = steps[idx]?._uid;
        if (removedId) {
            setOpenShortcut((prev) => (prev?.stepId === removedId ? null : prev));
        }
        updateSelectedMacro((m) => ({ ...m, steps: m.steps.filter((_, i) => i !== idx) }));
    };

    const addStep = (step) => {
        if (!selectedMacro || steps.length >= MAX_MACRO_STEPS) return;
        const nextStep = { ...step, _uid: createStepUid() };
        const targetMacroId = selectedMacro.id;
        updateSelectedMacro((m) =>
            m.steps.length >= MAX_MACRO_STEPS ? m : { ...m, steps: [...m.steps, nextStep] },
        );
        if (nextStep.kind.startsWith("key_")) {
            requestAnimationFrame(() => setOpenShortcut({ macroId: targetMacroId, stepId: nextStep._uid }));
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
                    <div className={mergeClasses(styles.rowDesc, styles.macroEmptyList)}>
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
                                    className={mergeClasses(
                                        styles.macroListRow,
                                        isSelected && styles.macroListRowOn,
                                    )}
                                    onClick={() => selectMacro(m.id)}
                                >
                                    <button
                                        type="button"
                                        aria-current={isSelected ? "true" : undefined}
                                        className={styles.macroListTrigger}
                                        onClick={(e) => {
                                            e.stopPropagation();
                                            selectMacro(m.id);
                                        }}
                                    >
                                        <span className={styles.macroListName}>
                                            {m.name.trim() || t("macroUntitled")}
                                        </span>
                                        <span className={styles.macroBadge}>
                                            {t("macroStepsCount", { count: m.steps.length })}
                                        </span>
                                        {isNew && (
                                            <span
                                                className={mergeClasses(
                                                    styles.macroBadge,
                                                    styles.macroBadgeNew,
                                                )}
                                            >
                                                {t("macroNewBadge")}
                                            </span>
                                        )}
                                        {isModified && (
                                            <span
                                                className={mergeClasses(
                                                    styles.macroBadge,
                                                    styles.macroBadgeDirty,
                                                )}
                                            >
                                                {t("macroUnsaved")}
                                            </span>
                                        )}
                                        {assigned.length > 0 && (
                                            <span className={styles.rowDesc}>
                                                {t("macroAssignedTo", { buttons: assigned.join(", ") })}
                                            </span>
                                        )}
                                    </button>
                                    <div className={styles.rowControl} onClick={(e) => e.stopPropagation()}>
                                        <button
                                            type="button"
                                            className={styles.modBtn}
                                            onClick={() => handleDuplicateMacro(m)}
                                        >
                                            {t("macroDuplicate")}
                                        </button>
                                        <button
                                            type="button"
                                            className={styles.modBtn}
                                            onClick={() => handleDeleteMacro(m.id)}
                                        >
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
                                        <span
                                            className={mergeClasses(
                                                styles.macroListName,
                                                styles.macroListNameDeleted,
                                            )}
                                        >
                                            {m.name.trim() || t("macroUntitled")}
                                        </span>
                                        <span
                                            className={mergeClasses(
                                                styles.macroBadge,
                                                styles.macroBadgeDelete,
                                            )}
                                        >
                                            {t("macroPendingDelete")}
                                        </span>
                                        {assigned.length > 0 && (
                                            <span className={styles.rowDesc}>
                                                {t("macroWillUnassign", { buttons: assigned.join(", ") })}
                                            </span>
                                        )}
                                    </div>
                                    <div className={styles.rowControl}>
                                        <button
                                            type="button"
                                            className={styles.modBtn}
                                            onClick={() => handleRestoreMacro(m)}
                                        >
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
                            className={styles.macroNameInput}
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
                                const opValue = isDelay
                                    ? "delay_ms"
                                    : isMouse
                                      ? "mouse_action"
                                      : "key_shortcut";
                                const opLabel = (macroOps.find(([op]) => op === opValue) ?? macroOps[0])[1];
                                const stepMouseLabel = (mouseButtons.find(([b]) => b === step.button) ??
                                    mouseButtons[0])[1];
                                const stepPickerOpen =
                                    !isDelay &&
                                    !isMouse &&
                                    openShortcut?.macroId === activeId &&
                                    openShortcut?.stepId === step._uid;
                                const stepKeys = Array.isArray(step.keys)
                                    ? step.keys
                                    : step.key
                                      ? splitKeySpecToKeys(step.key)
                                      : [];
                                const mouseActionValue =
                                    step.kind === "mouse_down" || step.kind === "mouse_up"
                                        ? step.kind
                                        : "mouse_tap";
                                const keyActionValue =
                                    step.kind === "key_down" || step.kind === "key_up"
                                        ? step.kind
                                        : "key_tap";
                                return (
                                    <div key={step._uid} className={styles.macroStepRow}>
                                        <span className={styles.macroStepIdx}>{idx + 1}.</span>
                                        <Dropdown
                                            aria-label={`#${idx + 1}`}
                                            className={styles.dropdownCompact}
                                            value={opLabel}
                                            selectedOptions={[opValue]}
                                            onOptionSelect={(_, d) => changeStepOp(idx, d.optionValue)}
                                        >
                                            {macroOps.map(([op, l]) => (
                                                <Option key={op} value={op}>
                                                    {l}
                                                </Option>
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
                                                    if (v !== null)
                                                        updateStep(idx, {
                                                            ms: Math.max(0, Math.min(5000, v)),
                                                        });
                                                }}
                                            />
                                        ) : isMouse ? (
                                            <Dropdown
                                                aria-label={t("kindMouse")}
                                                className={styles.dropdownCompact}
                                                value={stepMouseLabel}
                                                selectedOptions={[step.button ?? "left"]}
                                                onOptionSelect={(_, d) =>
                                                    updateStep(idx, { button: d.optionValue })
                                                }
                                            >
                                                {mouseButtons.map(([b, l]) => (
                                                    <Option key={b} value={b}>
                                                        {l}
                                                    </Option>
                                                ))}
                                            </Dropdown>
                                        ) : (
                                            <ShortcutPickerButton
                                                keys={stepKeys}
                                                open={stepPickerOpen}
                                                onOpenChange={(nextOpen) =>
                                                    setOpenShortcut((prev) =>
                                                        nextOpen
                                                            ? { macroId: activeId, stepId: step._uid }
                                                            : prev?.macroId === activeId &&
                                                                prev?.stepId === step._uid
                                                              ? null
                                                              : prev,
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
                                                        updateStep(idx, {
                                                            kind: nextKind,
                                                            button: step.button ?? "left",
                                                        })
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
                                                <button
                                                    type="button"
                                                    className={styles.iconBtn}
                                                    disabled={idx === 0}
                                                    onClick={() => moveStep(idx, -1)}
                                                    aria-label={t("macroStepMoveUp")}
                                                >
                                                    ↑
                                                </button>
                                                <button
                                                    type="button"
                                                    className={styles.iconBtn}
                                                    disabled={idx === steps.length - 1}
                                                    onClick={() => moveStep(idx, 1)}
                                                    aria-label={t("macroStepMoveDown")}
                                                >
                                                    ↓
                                                </button>
                                                <button
                                                    type="button"
                                                    className={styles.iconBtn}
                                                    onClick={() => removeStep(idx)}
                                                    aria-label={t("clear")}
                                                >
                                                    ✕
                                                </button>
                                            </div>
                                        </div>
                                    </div>
                                );
                            })
                        )}
                        <div className={styles.macroAddBar}>
                            <button
                                type="button"
                                className={styles.modBtn}
                                disabled={steps.length >= MAX_MACRO_STEPS}
                                onClick={() => addStep({ kind: "key_tap", keys: [] })}
                            >
                                {t("macroAddKey")}
                            </button>
                            <button
                                type="button"
                                className={styles.modBtn}
                                disabled={steps.length >= MAX_MACRO_STEPS}
                                onClick={() => addStep({ kind: "mouse_tap", button: "left" })}
                            >
                                {t("macroAddMouse")}
                            </button>
                            <button
                                type="button"
                                className={styles.modBtn}
                                disabled={steps.length >= MAX_MACRO_STEPS}
                                onClick={() => addStep({ kind: "delay_ms", ms: 50 })}
                            >
                                {t("macroAddDelay")}
                            </button>
                        </div>
                    </div>
                </section>
            )}
            <div className={styles.footer}>
                {isListDirty && <span>{t("macroUnsavedHint")}</span>}
                <div className={styles.footerEnd}>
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
