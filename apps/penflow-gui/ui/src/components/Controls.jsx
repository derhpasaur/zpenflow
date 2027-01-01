import { useState } from "react";
import {
    Switch,
    Dropdown,
    Combobox,
    Option,
    OptionGroup,
    SpinButton,
    Slider,
    mergeClasses,
} from "@fluentui/react-components";
import {
    MIN_VDD_WIDTH,
    MIN_VDD_HEIGHT,
    MAX_VDD_WIDTH,
    MAX_VDD_HEIGHT,
    RESOLUTION_GROUPS,
    snapToStep,
    evenSpinValue,
    presetLabel,
} from "../lib/helpers.js";

export function Segmented({ label, value, options, onChange, compact = false, className, styles }) {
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

export function Row({ title, desc, children, styles }) {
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

export function SwitchRow({ title, desc, checked, onChange, styles }) {
    return (
        <Row title={title} desc={desc} styles={styles}>
            <Switch aria-label={title} checked={checked} onChange={(_, d) => onChange(d.checked)} />
        </Row>
    );
}

export function SliderCombobox({
    ariaLabel,
    value,
    min,
    max,
    step = 1,
    unit = "",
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
        let stripped = raw.trim();
        if (unit) {
            const escapedUnit = unit.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
            stripped = stripped.replace(new RegExp(`\\s*${escapedUnit}$`, "i"), "").trim();
        }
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
            {unit && <span className={styles.sliderUnit}>{unit}</span>}
            <Slider
                aria-label={ariaLabel}
                aria-valuetext={unit ? `${clamped} ${unit}` : String(clamped)}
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

export function ResolutionDropdown({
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
                        <Option key={o.value} value={o.value}>
                            {o.label}
                        </Option>
                    ))}
                </OptionGroup>
            )}
            {RESOLUTION_GROUPS.map((g) => (
                <OptionGroup key={g.key} label={t(g.labelKey)}>
                    {g.presets.map((p) => (
                        <Option key={p.key} value={p.key}>
                            {presetLabel(p, t)}
                        </Option>
                    ))}
                </OptionGroup>
            ))}
            <Option value="custom">{t("custom")}</Option>
        </Dropdown>
    );
}

export function CustomResolutionRow({ width, height, onChangeWidth, onChangeHeight, t, styles }) {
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
