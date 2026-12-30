export const DEFAULT_PRESSURE_CURVE = {
    x1: 0.25,
    y1: 0.25,
    x2: 0.75,
    y2: 0.75,
    input_min: 0.0,
    input_max: 1.0,
    output_min: 0.0,
    output_max: 1.0,
};

export const CURVE_PRESETS = [
    { key: "linear", labelKey: "curveLinear", x1: 0.25, y1: 0.25, x2: 0.75, y2: 0.75 },
    { key: "soft",   labelKey: "curveSoft",   x1: 0.15, y1: 0.45, x2: 0.45, y2: 0.85 },
    { key: "firm",   labelKey: "curveFirm",   x1: 0.55, y1: 0.15, x2: 0.85, y2: 0.55 },
];

export function normalizeCurve(c) {
    if (!c) return { ...DEFAULT_PRESSURE_CURVE };
    const clamp01 = (v, fb) => (typeof v === "number" && Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : fb);
    const input_min = Math.min(0.99, clamp01(c.input_min, 0.0));
    const rawInMax = clamp01(c.input_max, 1.0);
    // Tolerance avoids bumping valid 0.01-gap pairs like (0.05, 0.06) or (0.14, 0.15)
    // due to IEEE 754 representation of decimal tenths/hundredths.
    const input_max =
        rawInMax < input_min + 0.01 - 1e-6
            ? Math.min(1.0, Number((input_min + 0.01).toFixed(2)))
            : rawInMax;
    const output_min = clamp01(c.output_min, 0.0);
    const output_max = Math.max(output_min, clamp01(c.output_max, 1.0));
    return {
        x1: clamp01(c.x1, 0.25),
        y1: clamp01(c.y1, 0.25),
        x2: clamp01(c.x2, 0.75),
        y2: clamp01(c.y2, 0.75),
        input_min,
        input_max,
        output_min,
        output_max,
    };
}

export function curvePresetKey(c) {
    const nc = normalizeCurve(c);
    const eps = 0.005;
    if (
        Math.abs(nc.input_min) > eps ||
        Math.abs(nc.input_max - 1) > eps ||
        Math.abs(nc.output_min) > eps ||
        Math.abs(nc.output_max - 1) > eps
    ) {
        return "custom";
    }
    const match = CURVE_PRESETS.find(
        (p) =>
            Math.abs(nc.x1 - p.x1) <= eps &&
            Math.abs(nc.y1 - p.y1) <= eps &&
            Math.abs(nc.x2 - p.x2) <= eps &&
            Math.abs(nc.y2 - p.y2) <= eps,
    );
    return match ? match.key : "custom";
}

export function curvesEqual(a, b) {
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

function cubicCoord(c1, c2, t) {
    const inv = 1 - t;
    return 3 * inv * inv * t * c1 + 3 * inv * t * t * c2 + t * t * t;
}

export function evalBezierAtX(c, u) {
    if (u <= 0) return 0;
    if (u >= 1) return 1;
    let lo = 0;
    let hi = 1;
    for (let i = 0; i < 20; i++) {
        const mid = 0.5 * (lo + hi);
        if (cubicCoord(c.x1, c.x2, mid) < u) lo = mid;
        else hi = mid;
    }
    return cubicCoord(c.y1, c.y2, 0.5 * (lo + hi));
}