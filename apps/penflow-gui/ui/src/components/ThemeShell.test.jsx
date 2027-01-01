import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, act } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const { mockInvoke, mockListen, listeners } = vi.hoisted(() => {
    const listeners = new Map();
    return {
        listeners,
        mockInvoke: vi.fn(),
        mockListen: vi.fn(async (event, handler) => {
            listeners.set(event, handler);
            return () => {
                listeners.delete(event);
            };
        }),
    };
});

vi.mock("@tauri-apps/api/core", () => ({
    invoke: mockInvoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
    listen: mockListen,
}));

vi.mock("../App.jsx", () => ({
    default: function MockApp({ onThemeChange }) {
        return (
            <div>
                <button type="button" onClick={() => onThemeChange("light")}>
                    Set Light
                </button>
                <button type="button" onClick={() => onThemeChange("dark")}>
                    Set Dark
                </button>
                <button type="button" onClick={() => onThemeChange("system")}>
                    Set System
                </button>
            </div>
        );
    },
}));

import ThemeShell, {
    THEME_STORAGE_KEY,
    ACCENT_STORAGE_KEY,
    readStoredTheme,
    normalizeAccentHex,
    readStoredAccent,
    resolveTheme,
} from "./ThemeShell.jsx";

describe("ThemeShell pure helpers", () => {
    beforeEach(() => {
        localStorage.clear();
    });

    it("reads and validates stored theme and accent values", () => {
        expect(readStoredTheme()).toBe("system");
        localStorage.setItem(THEME_STORAGE_KEY, "dark");
        expect(readStoredTheme()).toBe("dark");
        localStorage.setItem(THEME_STORAGE_KEY, "bogus");
        expect(readStoredTheme()).toBe("system");

        expect(normalizeAccentHex(" #AAbbCC ")).toBe("#aabbcc");
        expect(normalizeAccentHex("aabbcc")).toBeNull();
        localStorage.setItem(ACCENT_STORAGE_KEY, "#12AB34");
        expect(readStoredAccent()).toBe("#12ab34");
    });

    it("resolves effective theme from preference and OS dark mode", () => {
        expect(resolveTheme("light", true)).toBe("light");
        expect(resolveTheme("dark", false)).toBe("dark");
        expect(resolveTheme("system", true)).toBe("dark");
        expect(resolveTheme("system", false)).toBe("light");
    });
});

describe("ThemeShell component", () => {
    beforeEach(() => {
        localStorage.clear();
        listeners.clear();
        document.documentElement.dataset.theme = "";
        mockInvoke.mockImplementation(async (cmd) => {
            if (cmd === "system_theme_is_dark") return true;
            if (cmd === "system_accent_color") return "#0078D4";
            return null;
        });
    });

    it("hydrates OS theme/accent from Tauri and persists user theme changes", async () => {
        const user = userEvent.setup();
        render(<ThemeShell />);

        await waitFor(() => {
            expect(document.documentElement.dataset.theme).toBe("dark");
            expect(localStorage.getItem(ACCENT_STORAGE_KEY)).toBe("#0078d4");
        });

        await user.click(screen.getByRole("button", { name: "Set Light" }));
        expect(document.documentElement.dataset.theme).toBe("light");
        expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("light");

        await user.click(screen.getByRole("button", { name: "Set System" }));
        await waitFor(() => {
            expect(document.documentElement.dataset.theme).toBe("dark");
        });

        act(() => {
            listeners.get("system-theme-changed")?.({ payload: false });
        });
        expect(document.documentElement.dataset.theme).toBe("light");
    });
});
