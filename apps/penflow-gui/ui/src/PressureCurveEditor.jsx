import React, { useCallback, useId, useMemo, useRef, useState } from "react";
import { tokens } from "@fluentui/react-components";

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

function cubicCoord(c1, c2, t) {
    const inv = 1 - t;
    return 3 * inv * inv * t * c1 + 3 * inv * t * t * c2 + t * t * t;
}

function evalBezierAtX(c, u) {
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

export default function PressureCurveEditor({ curve, onChange, onPreview, t }) {
    const svgRef = useRef(null);
    const activePointerRef = useRef(null);
    const [dragging, setDragging] = useState(null); // "h1" | "h2" | "p0" | "p3" | null

    const clipBaseId = useId();
    const innerClipId = `${clipBaseId}-inner`;
    const outerClipId = `${clipBaseId}-outer`;

    const pad = 16;
    const size = 228;
    const plotRadius = 6;
    const borderWidth = 2.2;
    const halfBorder = borderWidth / 2;
    const toSvgX = (nx) => pad + nx * size;
    const toSvgY = (ny) => pad + (1 - ny) * size;

    const spanX = Math.max(0.01, curve.input_max - curve.input_min);
    const spanY = Math.max(0, curve.output_max - curve.output_min);

    const hasDeadzone =
        curve.input_min > 0 ||
        curve.input_max < 1 ||
        curve.output_min > 0 ||
        curve.output_max < 1;

    const deadzonePath = useMemo(() => {
        if (!hasDeadzone) return "";
        const outer = `M${pad},${pad} H${pad + size} V${pad + size} H${pad} Z`;
        if (spanY <= 0) return outer;
        const ax1 = toSvgX(curve.input_min);
        const ay1 = toSvgY(curve.output_max);
        const ax2 = toSvgX(curve.input_max);
        const ay2 = toSvgY(curve.output_min);
        return `${outer} M${ax1},${ay1} H${ax2} V${ay2} H${ax1} Z`;
    }, [hasDeadzone, curve.input_min, curve.input_max, curve.output_min, curve.output_max, spanY]);

    // Map normalized Bézier handle coords [0, 1] into the active deadzone frame.
    const h1 = {
        x: toSvgX(curve.input_min + curve.x1 * spanX),
        y: toSvgY(curve.output_min + curve.y1 * spanY),
    };
    const h2 = {
        x: toSvgX(curve.input_min + curve.x2 * spanX),
        y: toSvgY(curve.output_min + curve.y2 * spanY),
    };
    const p0 = { x: toSvgX(curve.input_min), y: toSvgY(curve.output_min) };
    const p3 = { x: toSvgX(curve.input_max), y: toSvgY(curve.output_max) };

    const activePath = useMemo(() => {
        const pts = [];
        const steps = 48;
        for (let i = 0; i <= steps; i++) {
            const u = i / steps;
            const x = curve.input_min + u * spanX;
            const y = curve.output_min + evalBezierAtX(curve, u) * spanY;
            pts.push(`${i === 0 ? "M" : "L"}${toSvgX(x).toFixed(1)},${toSvgY(y).toFixed(1)}`);
        }
        return pts.join(" ");
    }, [curve, spanX, spanY]);

    const commitCurve = useCallback(
        (next) => {
            onPreview?.(next);
            onChange(next);
        },
        [onChange, onPreview],
    );

    const endDrag = useCallback((e) => {
        if (e && activePointerRef.current !== null && e.pointerId !== activePointerRef.current) {
            return;
        }
        activePointerRef.current = null;
        setDragging(null);
    }, []);

    const startDrag = (id, e) => {
        if (e.pointerType === "mouse" && e.button !== 0) return;
        if (activePointerRef.current !== null) return;
        e.stopPropagation();
        activePointerRef.current = e.pointerId;
        e.currentTarget.setPointerCapture(e.pointerId);
        setDragging(id);
    };

    const updateFromClientXY = useCallback(
        (target, clientX, clientY) => {
            const el = svgRef.current;
            if (!el) return;
            const rect = el.getBoundingClientRect();
            if (!rect.width || !rect.height) return;
            const svgX = ((clientX - rect.left) / rect.width) * (size + pad * 2);
            const svgY = ((clientY - rect.top) / rect.height) * (size + pad * 2);
            const graphX = Math.min(1, Math.max(0, (svgX - pad) / size));
            const graphY = Math.min(1, Math.max(0, 1 - (svgY - pad) / size));

            if (target === "p0") {
                const maxInMin = Math.max(0, Number((curve.input_max - 0.01).toFixed(2)));
                const input_min = Math.min(maxInMin, Math.max(0, Number(graphX.toFixed(2))));
                const output_min = Math.min(curve.output_max, Math.max(0, Number(graphY.toFixed(2))));
                commitCurve({ ...curve, input_min, output_min });
                return;
            }

            if (target === "p3") {
                const minInMax = Math.min(1, Number((curve.input_min + 0.01).toFixed(2)));
                const input_max = Math.min(1, Math.max(minInMax, Number(graphX.toFixed(2))));
                const output_max = Math.min(1, Math.max(curve.output_min, Number(graphY.toFixed(2))));
                commitCurve({ ...curve, input_max, output_max });
                return;
            }

            const nx = Math.min(1, Math.max(0, (graphX - curve.input_min) / spanX));
            const ny = spanY > 0.001
                ? Math.min(1, Math.max(0, (graphY - curve.output_min) / spanY))
                : 0;
            const next =
                target === "h1"
                    ? { ...curve, x1: Number(nx.toFixed(3)), y1: Number(ny.toFixed(3)) }
                    : { ...curve, x2: Number(nx.toFixed(3)), y2: Number(ny.toFixed(3)) };
            commitCurve(next);
        },
        [commitCurve, curve, spanX, spanY],
    );

    const onHandleKeyDown = (target, e) => {
        const step = e.shiftKey ? 0.05 : 0.01;
        let dx = 0;
        let dy = 0;
        if (e.key === "ArrowLeft") dx = -step;
        else if (e.key === "ArrowRight") dx = step;
        else if (e.key === "ArrowUp") dy = step;
        else if (e.key === "ArrowDown") dy = -step;
        else return;
        e.preventDefault();

        if (target === "p0") {
            const maxInMin = Math.max(0, Number((curve.input_max - 0.01).toFixed(2)));
            const input_min = Math.min(maxInMin, Math.max(0, Number((curve.input_min + dx).toFixed(2))));
            const output_min = Math.min(curve.output_max, Math.max(0, Number((curve.output_min + dy).toFixed(2))));
            commitCurve({ ...curve, input_min, output_min });
            return;
        }

        if (target === "p3") {
            const minInMax = Math.min(1, Number((curve.input_min + 0.01).toFixed(2)));
            const input_max = Math.min(1, Math.max(minInMax, Number((curve.input_max + dx).toFixed(2))));
            const output_max = Math.min(1, Math.max(curve.output_min, Number((curve.output_max + dy).toFixed(2))));
            commitCurve({ ...curve, input_max, output_max });
            return;
        }

        const keyX = target === "h1" ? "x1" : "x2";
        const keyY = target === "h1" ? "y1" : "y2";
        const next = {
            ...curve,
            [keyX]: Number(Math.min(1, Math.max(0, curve[keyX] + dx)).toFixed(3)),
            [keyY]: Number(Math.min(1, Math.max(0, curve[keyY] + dy)).toFixed(3)),
        };
        commitCurve(next);
    };

    const pct = (v) => `${Math.round(v * 100)}%`;

    return (
        <div style={{ display: "flex", flexDirection: "column", alignItems: "center", padding: "12px 0 10px" }}>
            <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
                <div
                    style={{
                        display: "flex",
                        flexDirection: "column",
                        justifyContent: "space-between",
                        alignItems: "flex-end",
                        height: "228px",
                        fontSize: "11px",
                        color: tokens.colorNeutralForeground3,
                        minWidth: "36px",
                    }}
                >
                    <span>100%</span>
                    <span>{t("curveAxisOutput")}</span>
                    <span>0%</span>
                </div>
                <svg
                    ref={svgRef}
                    viewBox={`0 0 ${size + pad * 2} ${size + pad * 2}`}
                    style={{ width: "260px", height: "260px", touchAction: "none", overflow: "visible" }}
                    onPointerMove={(e) => {
                        if (dragging && e.pointerId === activePointerRef.current) {
                            updateFromClientXY(dragging, e.clientX, e.clientY);
                        }
                    }}
                    onPointerUp={endDrag}
                    onPointerCancel={endDrag}
                >
                    <defs>
                        <clipPath id={innerClipId}>
                            <rect x={pad} y={pad} width={size} height={size} rx={plotRadius} />
                        </clipPath>
                        <clipPath id={outerClipId}>
                            <rect
                                x={pad - halfBorder}
                                y={pad - halfBorder}
                                width={size + borderWidth}
                                height={size + borderWidth}
                                rx={plotRadius + halfBorder}
                            />
                        </clipPath>
                    </defs>

                    {/* Plot background */}
                    <rect
                        x={pad}
                        y={pad}
                        width={size}
                        height={size}
                        rx={plotRadius}
                        fill="var(--pf-curve-plot-bg)"
                    />

                    {/* Interior layers clipped to the rounded plot frame */}
                    <g clipPath={`url(#${innerClipId})`}>
                        {/* Deadzone shaded region (single evenodd path prevents corner double-shading) */}
                        {hasDeadzone && (
                            <path
                                d={deadzonePath}
                                fill="var(--pf-curve-deadzone)"
                                fillRule="evenodd"
                            />
                        )}
                        {/* 4x4 grid */}
                        {[0.25, 0.5, 0.75].map((g) => (
                            <g key={g} stroke="var(--pf-curve-grid)" strokeWidth="1">
                                <line x1={toSvgX(g)} y1={pad} x2={toSvgX(g)} y2={pad + size} />
                                <line x1={pad} y1={toSvgY(g)} x2={pad + size} y2={toSvgY(g)} />
                            </g>
                        ))}
                        {/* Linear diagonal reference */}
                        <line
                            x1={toSvgX(0)}
                            y1={toSvgY(0)}
                            x2={toSvgX(1)}
                            y2={toSvgY(1)}
                            stroke="var(--pf-curve-diag)"
                            strokeDasharray="4 4"
                        />
                        {/* Threshold guide lines when endpoints are inset */}
                        {curve.output_min > 0 && curve.input_min > 0 && (
                            <line
                                x1={toSvgX(0)}
                                y1={p0.y}
                                x2={toSvgX(1)}
                                y2={p0.y}
                                stroke="var(--pf-curve-guide)"
                                strokeWidth="1"
                                strokeDasharray="3 3"
                            />
                        )}
                        {curve.input_max < 1 && curve.output_max > 0 && (
                            <line
                                x1={p3.x}
                                y1={toSvgY(0)}
                                x2={p3.x}
                                y2={toSvgY(1)}
                                stroke="var(--pf-curve-guide)"
                                strokeWidth="1"
                                strokeDasharray="3 3"
                            />
                        )}
                        {curve.input_min > 0 && (
                            <line
                                x1={p0.x}
                                y1={p0.y}
                                x2={p0.x}
                                y2={toSvgY(1)}
                                stroke="var(--pf-curve-guide)"
                                strokeWidth="1.5"
                                strokeDasharray="3 3"
                            />
                        )}
                        {curve.output_max < 1 && (
                            <line
                                x1={toSvgX(0)}
                                y1={p3.y}
                                x2={p3.x}
                                y2={p3.y}
                                stroke="var(--pf-curve-guide)"
                                strokeWidth="1.5"
                                strokeDasharray="3 3"
                            />
                        )}
                    </g>

                    {/* Plot border drawn over clipped interior so edges stay uniform */}
                    <rect
                        x={pad}
                        y={pad}
                        width={size}
                        height={size}
                        rx={plotRadius}
                        fill="none"
                        stroke="var(--pf-curve-plot-stroke)"
                        strokeWidth={borderWidth}
                        pointerEvents="none"
                    />

                    {/* Zero-floor & saturation-ceiling segments clipped to outer border contour */}
                    <g clipPath={`url(#${outerClipId})`}>
                        {curve.input_min > 0 && (
                            <line
                                x1={toSvgX(0)}
                                y1={toSvgY(0)}
                                x2={toSvgX(curve.input_min)}
                                y2={toSvgY(0)}
                                stroke={tokens.colorBrandStroke1}
                                strokeWidth="2.2"
                                strokeDasharray="3 3"
                            />
                        )}
                        {curve.input_max < 1 && (
                            <line
                                x1={p3.x}
                                y1={p3.y}
                                x2={toSvgX(1)}
                                y2={p3.y}
                                stroke={tokens.colorBrandStroke1}
                                strokeWidth="2.2"
                            />
                        )}
                    </g>

                    {/* Activation step */}
                    {curve.output_min > 0 && (
                        <line
                            x1={p0.x}
                            y1={toSvgY(0)}
                            x2={p0.x}
                            y2={p0.y}
                            stroke={tokens.colorBrandStroke1}
                            strokeWidth="1.5"
                            strokeDasharray="3 3"
                        />
                    )}
                    {/* Tangent lines */}
                    <line x1={p0.x} y1={p0.y} x2={h1.x} y2={h1.y} stroke="var(--pf-curve-tangent)" strokeWidth="1.2" />
                    <line x1={p3.x} y1={p3.y} x2={h2.x} y2={h2.y} stroke="var(--pf-curve-tangent)" strokeWidth="1.2" />
                    {/* Active Bézier response curve */}
                    <path d={activePath} fill="none" stroke={tokens.colorBrandStroke1} strokeWidth="2.5" strokeLinecap="round" />
                    {/* Draggable endpoint handles (input deadzone / saturation & output min / max) */}
                    {[
                        { id: "p0", pt: p0, nx: curve.input_min, ny: curve.output_min, label: t("curveStartPoint") },
                        { id: "p3", pt: p3, nx: curve.input_max, ny: curve.output_max, label: t("curveEndPoint") },
                    ].map(({ id, pt, nx, ny, label }) => (
                        <circle
                            key={id}
                            cx={pt.x}
                            cy={pt.y}
                            r={dragging === id ? 7.5 : 6}
                            fill={tokens.colorBrandStroke1}
                            stroke={tokens.colorNeutralBackground1}
                            strokeWidth="2"
                            tabIndex={0}
                            role="slider"
                            aria-label={label}
                            aria-valuemin={0}
                            aria-valuemax={100}
                            aria-valuenow={Math.round(nx * 100)}
                            aria-valuetext={`${pct(nx)}, ${pct(ny)}`}
                            style={{ cursor: dragging === id ? "grabbing" : "grab" }}
                            onPointerDown={(e) => startDrag(id, e)}
                            onLostPointerCapture={endDrag}
                            onKeyDown={(e) => onHandleKeyDown(id, e)}
                        />
                    ))}
                    {/* Draggable Bézier control handles */}
                    {[
                        { id: "h1", pt: h1, nx: curve.x1, ny: curve.y1, label: t("curveControlPoint1") },
                        { id: "h2", pt: h2, nx: curve.x2, ny: curve.y2, label: t("curveControlPoint2") },
                    ].map(({ id, pt, nx, ny, label }) => (
                        <circle
                            key={id}
                            cx={pt.x}
                            cy={pt.y}
                            r={dragging === id ? 7.5 : 6}
                            fill={tokens.colorNeutralBackground1}
                            stroke={tokens.colorBrandStroke1}
                            strokeWidth="2.5"
                            tabIndex={0}
                            role="slider"
                            aria-label={label}
                            aria-valuemin={0}
                            aria-valuemax={100}
                            aria-valuenow={Math.round(nx * 100)}
                            aria-valuetext={`${pct(nx)}, ${pct(ny)}`}
                            style={{ cursor: dragging === id ? "grabbing" : "grab" }}
                            onPointerDown={(e) => startDrag(id, e)}
                            onLostPointerCapture={endDrag}
                            onKeyDown={(e) => onHandleKeyDown(id, e)}
                        />
                    ))}
                </svg>
            </div>
            <div
                style={{
                    display: "flex",
                    justifyContent: "space-between",
                    width: "228px",
                    marginLeft: "44px",
                    fontSize: "11px",
                    color: tokens.colorNeutralForeground3,
                }}
            >
                <span>0%</span>
                <span>{t("curveAxisInput")}</span>
                <span>100%</span>
            </div>
            <div
                style={{
                    display: "flex",
                    justifyContent: "space-between",
                    width: "228px",
                    marginLeft: "44px",
                    marginTop: "6px",
                    fontSize: "11px",
                    color: tokens.colorNeutralForeground2,
                }}
            >
                <span>{t("curveInputRange", { min: pct(curve.input_min), max: pct(curve.input_max) })}</span>
                <span>{t("curveOutputRange", { min: pct(curve.output_min), max: pct(curve.output_max) })}</span>
            </div>
        </div>
    );
}