import { describe, it, expect, vi } from "vitest";
import { screen, fireEvent } from "@testing-library/react";
import PressureCurveEditor from "./PressureCurveEditor.jsx";
import { DEFAULT_PRESSURE_CURVE } from "../lib/pressureCurve.js";
import { renderWithFluent, tEn } from "../test/testUtils.jsx";

describe("PressureCurveEditor", () => {
    it("renders all four draggable slider handles with accessible labels", () => {
        renderWithFluent(
            <PressureCurveEditor
                curve={DEFAULT_PRESSURE_CURVE}
                onChange={vi.fn()}
                onPreview={vi.fn()}
                t={tEn}
            />,
        );

        expect(screen.getByRole("slider", { name: tEn("curveStartPoint") })).toHaveAttribute(
            "aria-valuenow",
            "0",
        );
        expect(screen.getByRole("slider", { name: tEn("curveEndPoint") })).toHaveAttribute(
            "aria-valuenow",
            "100",
        );
        expect(screen.getByRole("slider", { name: tEn("curveControlPoint1") })).toHaveAttribute(
            "aria-valuenow",
            "25",
        );
        expect(screen.getByRole("slider", { name: tEn("curveControlPoint2") })).toHaveAttribute(
            "aria-valuenow",
            "75",
        );
    });

    it("nudges control points with Arrow and Shift+Arrow keys", () => {
        const onChange = vi.fn();
        const onPreview = vi.fn();

        renderWithFluent(
            <PressureCurveEditor
                curve={DEFAULT_PRESSURE_CURVE}
                onChange={onChange}
                onPreview={onPreview}
                t={tEn}
            />,
        );

        const h1 = screen.getByRole("slider", { name: tEn("curveControlPoint1") });
        fireEvent.keyDown(h1, { key: "ArrowRight" });
        expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ x1: 0.26, y1: 0.25 }));
        expect(onPreview).toHaveBeenLastCalledWith(expect.objectContaining({ x1: 0.26, y1: 0.25 }));

        fireEvent.keyDown(h1, { key: "ArrowUp", shiftKey: true });
        expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ x1: 0.25, y1: 0.3 }));
    });

    it("keeps a minimum 0.01 gap between input_min and input_max when nudging endpoints", () => {
        const onChange = vi.fn();
        const tightCurve = { ...DEFAULT_PRESSURE_CURVE, input_min: 0.49, input_max: 0.5 };

        renderWithFluent(<PressureCurveEditor curve={tightCurve} onChange={onChange} t={tEn} />);

        const p0 = screen.getByRole("slider", { name: tEn("curveStartPoint") });
        fireEvent.keyDown(p0, { key: "ArrowRight", shiftKey: true });
        expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ input_min: 0.49 }));

        const p3 = screen.getByRole("slider", { name: tEn("curveEndPoint") });
        fireEvent.keyDown(p3, { key: "ArrowLeft", shiftKey: true });
        expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ input_max: 0.5 }));
    });
});
