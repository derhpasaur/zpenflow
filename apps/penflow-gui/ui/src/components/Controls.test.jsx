import { describe, it, expect, vi } from "vitest";
import { screen, fireEvent } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Segmented, SliderCombobox, CustomResolutionRow } from "./Controls.jsx";
import { renderWithFluent, mockStyles, tEn } from "../test/testUtils.jsx";

describe("Segmented", () => {
    it("marks the active radio and emits selected values", async () => {
        const user = userEvent.setup();
        const onChange = vi.fn();

        renderWithFluent(
            <Segmented
                label="Codec"
                value="hevc"
                options={[
                    { value: "hevc", label: "HEVC" },
                    { value: "h264", label: "H.264" },
                ]}
                onChange={onChange}
                styles={mockStyles}
            />,
        );

        expect(screen.getByRole("radio", { name: "HEVC" })).toHaveAttribute("aria-checked", "true");
        await user.click(screen.getByRole("radio", { name: "H.264" }));
        expect(onChange).toHaveBeenCalledWith("h264");
    });
});

describe("SliderCombobox", () => {
    it("strips an optional unit suffix, snaps to step, and commits on Enter", async () => {
        const user = userEvent.setup();
        const onChange = vi.fn();

        renderWithFluent(
            <SliderCombobox
                ariaLabel="Bitrate"
                value={50}
                min={5}
                max={100}
                step={5}
                unit="Mbps"
                presets={[20, 50, 100]}
                onChange={onChange}
                styles={mockStyles}
            />,
        );

        const combo = screen.getByRole("combobox", { name: "Bitrate" });
        await user.clear(combo);
        await user.type(combo, "63 Mbps{Enter}");
        expect(onChange).toHaveBeenCalledWith(65);
    });

    it("works cleanly when unit is omitted and discards edits on Escape", async () => {
        const user = userEvent.setup();
        const onChange = vi.fn();

        renderWithFluent(
            <SliderCombobox
                ariaLabel="Plain value"
                value={60}
                min={24}
                max={165}
                step={1}
                presets={[60, 120]}
                onChange={onChange}
                styles={mockStyles}
            />,
        );

        expect(screen.getByRole("slider", { name: "Plain value" })).toHaveAttribute("aria-valuetext", "60");

        const combo = screen.getByRole("combobox", { name: "Plain value" });
        await user.clear(combo);
        await user.type(combo, "99{Escape}");
        expect(onChange).not.toHaveBeenCalled();
        expect(combo).toHaveValue("60");
    });
});

describe("CustomResolutionRow", () => {
    it("rounds odd widths up to even values within VDD bounds", () => {
        const onChangeWidth = vi.fn();
        const onChangeHeight = vi.fn();

        renderWithFluent(
            <CustomResolutionRow
                width={1920}
                height={1080}
                onChangeWidth={onChangeWidth}
                onChangeHeight={onChangeHeight}
                t={tEn}
                styles={mockStyles}
            />,
        );

        const widthInput = screen.getByRole("spinbutton", { name: tEn("width") });
        fireEvent.change(widthInput, { target: { value: "1921" } });
        fireEvent.blur(widthInput);

        expect(onChangeWidth).toHaveBeenCalledWith(1922);
    });
});
