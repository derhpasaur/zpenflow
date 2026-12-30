import { useRef } from "react";
import { Button, Dropdown, Option, Slider } from "@fluentui/react-components";
import PressureCurveEditor from "../components/PressureCurveEditor.jsx";
import {
    DEFAULT_PRESSURE_CURVE,
    CURVE_PRESETS,
    normalizeCurve,
    curvePresetKey,
    curvesEqual,
} from "../lib/pressureCurve.js";
import { BUTTON_SLOTS } from "../lib/helpers.js";
import { Row } from "../components/Controls.jsx";
import { BindingRow } from "../components/BindingRow.jsx";

export function PenPage({ ctx }) {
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
        commitPressureCurve,
        previewPressureCurve,
        previewTiltSensitivity,
    } = ctx;
    const savedCurve = normalizeCurve(settings.pressure_curve);
    const curve = normalizeCurve(draftCurve);
    const isCurveDirty = !curvesEqual(curve, savedCurve);
    const presetKey = curvePresetKey(curve);
    const presetOptions = [
        ...CURVE_PRESETS.map((p) => ({ key: p.key, label: t(p.labelKey) })),
        { key: "custom", label: t("curveCustom") },
    ];
    const curvePresetLabel = (
        presetOptions.find((p) => p.key === presetKey) ?? presetOptions[presetOptions.length - 1]
    ).label;

    const rawTilt = typeof settings.tilt_sensitivity === "number" && Number.isFinite(settings.tilt_sensitivity)
        ? settings.tilt_sensitivity
        : 1.0;
    const tilt = Math.min(2.0, Math.max(0, rawTilt));

    const applyTilt = (next) => {
        previewTiltSensitivity(next);
        setSettings((prev) => (prev ? { ...prev, tilt_sensitivity: next } : prev));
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
        commitPressureCurve(normalizeCurve(draftCurve));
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
                {BUTTON_SLOTS.map(({ id, labelKey }, idx) => (
                    <BindingRow
                        key={id}
                        label={t(labelKey)}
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
                        value={curvePresetLabel}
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
                <div className={styles.curveSection}>
                    <PressureCurveEditor
                        curve={curve}
                        onPreview={previewPressureCurve}
                        onChange={setDraftCurve}
                        t={t}
                    />
                    <div className={styles.curveActions}>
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