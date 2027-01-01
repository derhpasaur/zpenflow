import { describe, it, expect } from "vitest";
import {
    DEFAULT_PRESSURE_CURVE,
    CURVE_PRESETS,
    normalizeCurve,
    curvePresetKey,
    curvesEqual,
    evalBezierAtX,
} from "./pressureCurve.js";

describe("normalizeCurve", () => {
    it("returns default curve for nullish input", () => {
        expect(normalizeCurve(null)).toEqual(DEFAULT_PRESSURE_CURVE);
        expect(normalizeCurve(undefined)).toEqual(DEFAULT_PRESSURE_CURVE);
    });

    it("clamps out-of-range and non-finite fields", () => {
        const c = normalizeCurve({
            x1: -2,
            y1: 5,
            x2: Number.NaN,
            y2: Infinity,
            input_min: 1.5,
            input_max: 0.2,
            output_min: 0.7,
            output_max: 0.3,
        });
        expect(c.x1).toBe(0);
        expect(c.y1).toBe(1);
        expect(c.x2).toBe(0.75);
        expect(c.y2).toBe(0.75);
        expect(c.input_min).toBe(0.99);
        expect(c.input_max).toBe(1);
        expect(c.output_min).toBe(0.7);
        expect(c.output_max).toBe(0.7);
    });

    it("preserves exact 0.01-gap decimal pairs without IEEE 754 drift", () => {
        expect(normalizeCurve({ input_min: 0.05, input_max: 0.06 })).toMatchObject({
            input_min: 0.05,
            input_max: 0.06,
        });
        expect(normalizeCurve({ input_min: 0.14, input_max: 0.15 })).toMatchObject({
            input_min: 0.14,
            input_max: 0.15,
        });
    });
});

describe("curvePresetKey & curvesEqual", () => {
    it("identifies built-in presets and custom deviations", () => {
        for (const preset of CURVE_PRESETS) {
            expect(curvePresetKey({ ...DEFAULT_PRESSURE_CURVE, ...preset })).toBe(preset.key);
        }
        expect(curvePresetKey({ ...DEFAULT_PRESSURE_CURVE, input_min: 0.1 })).toBe("custom");
        expect(curvePresetKey({ ...DEFAULT_PRESSURE_CURVE, x1: 0.4, y1: 0.6 })).toBe("custom");
    });

    it("compares curves with 1e-4 tolerance", () => {
        expect(curvesEqual(DEFAULT_PRESSURE_CURVE, { ...DEFAULT_PRESSURE_CURVE, x1: 0.25005 })).toBe(true);
        expect(curvesEqual(DEFAULT_PRESSURE_CURVE, { ...DEFAULT_PRESSURE_CURVE, x1: 0.26 })).toBe(false);
    });
});

describe("evalBezierAtX", () => {
    it("returns exact endpoints and matches identity for the linear preset", () => {
        expect(evalBezierAtX(DEFAULT_PRESSURE_CURVE, 0)).toBe(0);
        expect(evalBezierAtX(DEFAULT_PRESSURE_CURVE, 1)).toBe(1);
        expect(evalBezierAtX(DEFAULT_PRESSURE_CURVE, -0.5)).toBe(0);
        expect(evalBezierAtX(DEFAULT_PRESSURE_CURVE, 1.5)).toBe(1);

        for (const u of [0.1, 0.25, 0.5, 0.75, 0.9]) {
            expect(evalBezierAtX(DEFAULT_PRESSURE_CURVE, u)).toBeCloseTo(u, 4);
        }
    });

    it("orders soft > linear > firm at midpoint and stays monotonic", () => {
        const soft = CURVE_PRESETS.find((p) => p.key === "soft");
        const firm = CURVE_PRESETS.find((p) => p.key === "firm");

        expect(evalBezierAtX(soft, 0.5)).toBeGreaterThan(0.5);
        expect(evalBezierAtX(firm, 0.5)).toBeLessThan(0.5);

        let prev = -1;
        for (let i = 0; i <= 20; i++) {
            const val = evalBezierAtX(soft, i / 20);
            expect(val).toBeGreaterThanOrEqual(prev);
            prev = val;
        }
    });
});
