import { describe, it, expect, vi } from "vitest";
import { act, within, screen, fireEvent } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ShortcutPickerButton } from "./ShortcutPicker.jsx";
import { renderWithFluent, mockStyles, tEn } from "../test/testUtils.jsx";

describe("ShortcutPickerButton", () => {
    it("normalizes legacy modifiers and deduplicates repeated keys", () => {
        renderWithFluent(
            <ShortcutPickerButton
                keys={["Ctrl", "A", "A"]}
                onChange={vi.fn()}
                t={tEn}
                styles={mockStyles}
            />,
        );

        expect(screen.getByRole("button", { name: "LCtrl + A" })).toBeInTheDocument();
    });

    it("records modifier + key chords and keeps dialog open when Escape cancels recording", async () => {
        const user = userEvent.setup();
        const onChange = vi.fn();

        renderWithFluent(
            <ShortcutPickerButton
                keys={[]}
                onChange={onChange}
                t={tEn}
                styles={mockStyles}
            />,
        );

        await user.click(screen.getByRole("button", { name: tEn("setKey") }));

        // jsdom lacks layout metrics, so Tabster's findFirstFocusable skips dialog children
        // and leaves the trapped modalizer inactive (aria-hidden="true"). Focusing a real
        // control inside the dialog activates the modalizer just like a browser does.
        const hiddenDialog = screen.getByRole("dialog", { hidden: true });
        const recordBtn = within(hiddenDialog).getByRole("button", {
            name: "Record",
            hidden: true,
        });
        act(() => {
            recordBtn.focus();
        });

        expect(screen.getByRole("dialog")).toBeInTheDocument();

        // Start recording and cancel via Escape: recording stops, dialog stays open
        await user.click(screen.getByRole("button", { name: tEn("macroRecord") }));
        const recordingBtn = screen.getByRole("button", { name: tEn("macroRecording") });
        fireEvent.keyDown(recordingBtn, { key: "Escape", code: "Escape" });

        expect(screen.getByRole("dialog")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: tEn("macroRecord") })).toBeInTheDocument();
        expect(onChange).not.toHaveBeenCalled();

        // Start recording again and capture LCtrl + Z
        await user.click(screen.getByRole("button", { name: tEn("macroRecord") }));
        const activeBtn = screen.getByRole("button", { name: tEn("macroRecording") });
        fireEvent.keyDown(activeBtn, { key: "Control", code: "ControlLeft", ctrlKey: true });
        fireEvent.keyDown(activeBtn, { key: "z", code: "KeyZ", ctrlKey: true });

        expect(onChange).toHaveBeenCalledWith(["LCtrl", "Z"]);
    });

    it("filters keys by search query and shows empty state on no matches", async () => {
        const user = userEvent.setup();

        renderWithFluent(
            <ShortcutPickerButton
                keys={[]}
                onChange={vi.fn()}
                open={true}
                onOpenChange={vi.fn()}
                t={tEn}
                styles={mockStyles}
            />,
        );

        const search = screen.getByPlaceholderText(tEn("shortcutSearchPlaceholder"));
        await user.type(search, "zzzz-no-key");
        expect(screen.getByText(tEn("shortcutNoMatches"))).toBeInTheDocument();
    });
});