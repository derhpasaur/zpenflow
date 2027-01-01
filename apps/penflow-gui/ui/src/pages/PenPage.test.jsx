import { useState } from "react";
import { describe, it, expect, vi } from "vitest";
import { screen, fireEvent } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PenPage } from "./PenPage.jsx";
import { translator } from "../lib/i18n.js";
import { DEFAULT_SLOTS } from "../lib/helpers.js";
import { DEFAULT_PRESSURE_CURVE, CURVE_PRESETS } from "../lib/pressureCurve.js";
import { useStyles } from "../styles/appStyles.js";
import { renderWithFluent } from "../test/testUtils.jsx";
import { makeSettings } from "../test/fixtures.js";

const tEn = translator("en");

function renderPen({
    initialSettings = makeSettings(),
    initialSlots = DEFAULT_SLOTS.map((s) => ({ ...s, keys: [...s.keys] })),
    macros = [
        { id: "m1", name: "Undo Twice", steps: [{ _uid: "s1", kind: "key_tap", keys: ["LCtrl", "Z"] }] },
        { id: "m2", name: "Save", steps: [] },
    ],
} = {}) {
    const latest = {
        settings: initialSettings,
        slots: initialSlots,
        draftCurve: initialSettings.pressure_curve,
    };
    const openMacrosPage = vi.fn();
    const previewPressureCurve = vi.fn();
    const previewTiltSensitivity = vi.fn();
    const commitPressureCurve = vi.fn();

    function Harness() {
        const styles = useStyles();
        const [settings, setSettings] = useState(initialSettings);
        const [slots, setSlots] = useState(initialSlots);
        const [draftCurve, setDraftCurve] = useState(initialSettings.pressure_curve);
        latest.settings = settings;
        latest.slots = slots;
        latest.draftCurve = draftCurve;

        const handleCommitCurve = (nextCurve) => {
            commitPressureCurve(nextCurve);
            setDraftCurve(nextCurve);
            setSettings((prev) => ({ ...prev, pressure_curve: nextCurve }));
        };

        const ctx = {
            t: tEn,
            styles,
            slots,
            setSlots,
            macros,
            openMacrosPage,
            settings,
            setSettings,
            draftCurve,
            setDraftCurve,
            commitPressureCurve: handleCommitCurve,
            previewPressureCurve,
            previewTiltSensitivity,
        };
        return <PenPage ctx={ctx} />;
    }

    renderWithFluent(<Harness />);
    return {
        latest,
        openMacrosPage,
        previewPressureCurve,
        previewTiltSensitivity,
        commitPressureCurve,
    };
}

describe("PenPage", () => {
    it("updates button bindings, auto-selects first macro, and opens MacrosPage from Edit macros option", async () => {
        const user = userEvent.setup();
        const { latest, openMacrosPage } = renderPen();

        // Change Button 1 from Eraser to Macro -> auto-picks first macro ("m1").
        const btn1Kind = screen.getByRole("combobox", { name: tEn("button1") });
        await user.click(btn1Kind);
        await user.click(screen.getByRole("option", { name: tEn("kindMacro") }));
        expect(latest.slots[0]).toMatchObject({ kind: "macro", macroId: "m1" });

        // Open macro picker and trigger "Edit macros…".
        const macroDropdown = screen.getByRole("combobox", { name: tEn("kindMacro") });
        await user.click(macroDropdown);
        await user.click(screen.getByRole("option", { name: tEn("macroEditOption") }));
        expect(openMacrosPage).toHaveBeenCalledWith("m1");

        // Change Button 3 (Mouse) button & trigger mode.
        const mouseDropdown = screen.getByRole("combobox", { name: tEn("kindMouse") });
        await user.click(mouseDropdown);
        await user.click(screen.getByRole("option", { name: tEn("mouseMiddle") }));
        await user.click(screen.getByRole("radio", { name: tEn("modeHold") }));
        expect(latest.slots[2]).toMatchObject({ kind: "mouse", mouse: "middle", mode: "hold" });
    });

    it("previews pressure curve presets, enables Revert/Apply when dirty, and commits on Apply", async () => {
        const user = userEvent.setup();
        const { previewPressureCurve, commitPressureCurve } = renderPen();

        const revertBtn = screen.getByRole("button", { name: tEn("revertCurve") });
        const applyBtn = screen.getByRole("button", { name: tEn("applyCurve") });
        expect(revertBtn).toBeDisabled();
        expect(applyBtn).toBeDisabled();

        const softPreset = CURVE_PRESETS.find((p) => p.key === "soft");
        const curveDropdown = screen.getByRole("combobox", { name: tEn("pressureCurve") });
        await user.click(curveDropdown);
        await user.click(screen.getByRole("option", { name: tEn("curveSoft") }));

        expect(previewPressureCurve).toHaveBeenCalledWith({
            ...DEFAULT_PRESSURE_CURVE,
            x1: softPreset.x1,
            y1: softPreset.y1,
            x2: softPreset.x2,
            y2: softPreset.y2,
        });
        expect(commitPressureCurve).not.toHaveBeenCalled();
        expect(revertBtn).toBeEnabled();
        expect(applyBtn).toBeEnabled();

        // Revert restores saved linear curve and clears dirty state.
        await user.click(revertBtn);
        expect(previewPressureCurve).toHaveBeenLastCalledWith(DEFAULT_PRESSURE_CURVE);
        expect(revertBtn).toBeDisabled();
        expect(applyBtn).toBeDisabled();

        // Re-select Firm and Apply.
        const firmPreset = CURVE_PRESETS.find((p) => p.key === "firm");
        await user.click(curveDropdown);
        await user.click(screen.getByRole("option", { name: tEn("curveFirm") }));
        await user.click(applyBtn);

        expect(commitPressureCurve).toHaveBeenCalledWith({
            ...DEFAULT_PRESSURE_CURVE,
            x1: firmPreset.x1,
            y1: firmPreset.y1,
            x2: firmPreset.x2,
            y2: firmPreset.y2,
        });
        expect(applyBtn).toBeDisabled();

        // Reset sets draft back to linear and marks dirty against saved Firm curve.
        await user.click(screen.getByRole("button", { name: tEn("resetCurve") }));
        expect(previewPressureCurve).toHaveBeenLastCalledWith(DEFAULT_PRESSURE_CURVE);
        expect(applyBtn).toBeEnabled();
    });

    it("previews tilt sensitivity slider edits and resets to 1.00× only when double-clicking the thumb", () => {
        const { latest, previewTiltSensitivity } = renderPen({
            initialSettings: makeSettings({ tilt_sensitivity: 1.0 }),
        });

        const slider = screen.getByRole("slider", { name: tEn("tiltSensitivity") });
        fireEvent.change(slider, { target: { value: "30" } }); // 30 * 0.05 = 1.50
        expect(previewTiltSensitivity).toHaveBeenCalledWith(1.5);
        expect(latest.settings.tilt_sensitivity).toBe(1.5);
        expect(screen.getByText("1.50×")).toBeInTheDocument();

        const thumb = document.querySelector(".fui-Slider__thumb");
        expect(thumb).not.toBeNull();
        thumb.getBoundingClientRect = () => ({
            left: 50,
            right: 66,
            top: 10,
            bottom: 26,
            width: 16,
            height: 16,
            x: 50,
            y: 10,
            toJSON: () => {},
        });

        const wrap = slider.closest("div").parentElement;

        // Double-click outside thumb does not reset.
        fireEvent.mouseDown(wrap, { button: 0, detail: 1, clientX: 5, clientY: 5 });
        fireEvent.doubleClick(wrap, { clientX: 5, clientY: 5 });
        expect(latest.settings.tilt_sensitivity).toBe(1.5);

        // Double-click on thumb resets to 1.00×.
        fireEvent.mouseDown(wrap, { button: 0, detail: 1, clientX: 58, clientY: 18 });
        fireEvent.doubleClick(wrap, { clientX: 58, clientY: 18 });
        expect(previewTiltSensitivity).toHaveBeenLastCalledWith(1.0);
        expect(latest.settings.tilt_sensitivity).toBe(1.0);
        expect(screen.getByText("1.00×")).toBeInTheDocument();
    });
});
