import { useState } from "react";
import { describe, it, expect, vi } from "vitest";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MacrosPage } from "./MacrosPage.jsx";
import { renderWithFluent, mockStyles, tEn } from "../test/testUtils.jsx";

function MacrosHarness({ initialMacros = [], slots = [], commitMacros = vi.fn() }) {
    const [draftMacros, setDraftMacros] = useState(null);
    const [selectedMacroId, setSelectedMacroId] = useState(initialMacros[0]?.id ?? null);

    return (
        <MacrosPage
            ctx={{
                t: tEn,
                styles: mockStyles,
                macros: initialMacros,
                draftMacros,
                setDraftMacros,
                slots,
                selectedMacroId,
                setSelectedMacroId,
                commitMacros,
            }}
        />
    );
}

describe("MacrosPage", () => {
    it("creates a macro, adds a delay step, and commits via Save", async () => {
        const user = userEvent.setup();
        const commitMacros = vi.fn();

        renderWithFluent(<MacrosHarness commitMacros={commitMacros} />);

        const saveBtn = screen.getByRole("button", { name: tEn("saveMacro") });
        expect(saveBtn).toBeDisabled();

        await user.click(screen.getByRole("button", { name: tEn("macroNew") }));
        await user.click(screen.getByRole("button", { name: tEn("macroAddDelay") }));

        expect(saveBtn).toBeEnabled();
        await user.click(saveBtn);

        expect(commitMacros).toHaveBeenCalledTimes(1);
        expect(commitMacros.mock.calls[0][0]).toHaveLength(1);
        expect(commitMacros.mock.calls[0][0][0].steps).toEqual([
            expect.objectContaining({ kind: "delay_ms", ms: 50 }),
        ]);
    });

    it("supports soft-delete with Restore and Duplicate without breaking keyboard actions", async () => {
        const user = userEvent.setup();
        const saved = [
            {
                id: "m_undo",
                name: "Undo",
                steps: [{ _uid: "step_1", kind: "key_tap", keys: ["LCtrl", "Z"] }],
            },
        ];
        const slots = [{ kind: "macro", keys: [], mode: "hold", mouse: "left", macroId: "m_undo" }];

        renderWithFluent(<MacrosHarness initialMacros={saved} slots={slots} />);

        // Trigger Duplicate via keyboard focus + Enter
        const duplicateBtn = screen.getByRole("button", { name: tEn("macroDuplicate") });
        duplicateBtn.focus();
        await user.keyboard("{Enter}");
        expect(screen.getByDisplayValue("Undo (2)")).toBeInTheDocument();

        // Revert clears the unsaved duplicate
        await user.click(screen.getByRole("button", { name: tEn("revertMacro") }));
        expect(screen.queryByDisplayValue("Undo (2)")).not.toBeInTheDocument();

        // Deleting a saved macro moves it to pending-delete with a Restore action
        const [rowDeleteBtn] = screen.getAllByRole("button", { name: tEn("macroDelete") });
        await user.click(rowDeleteBtn);
        expect(screen.getByText(tEn("macroPendingDelete"))).toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("macroRestore") }));
        expect(screen.queryByText(tEn("macroPendingDelete"))).not.toBeInTheDocument();
        expect(screen.getByRole("button", { name: tEn("saveMacro") })).toBeDisabled();
    });
});
