import { useState } from "react";
import { Dropdown, Option } from "@fluentui/react-components";
import { mouseButtonOptions } from "../lib/helpers.js";
import { Segmented } from "./Controls.jsx";
import { ShortcutPickerButton } from "./ShortcutPicker.jsx";

export function BindingRow({ label, slot, onChange, macros, onEditMacros, t, styles }) {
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
                            <Option key={b} value={b}>
                                {l}
                            </Option>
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
                            <Option key={k} value={k}>
                                {l}
                            </Option>
                        ))}
                    </Dropdown>
                    {detail}
                </div>
            </div>
        </div>
    );
}
