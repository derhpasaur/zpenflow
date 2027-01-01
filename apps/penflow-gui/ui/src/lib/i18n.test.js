import { describe, it, expect } from "vitest";
import { resolveLanguage, translator } from "./i18n.js";

describe("resolveLanguage", () => {
    it("honors explicit en/zh overrides and falls back to system language", () => {
        expect(resolveLanguage("zh", false)).toBe("zh");
        expect(resolveLanguage("en", true)).toBe("en");
        expect(resolveLanguage("system", true)).toBe("zh");
        expect(resolveLanguage("system", false)).toBe("en");
        expect(resolveLanguage("unknown", true)).toBe("zh");
    });
});

describe("translator", () => {
    it("returns localized strings and interpolates variables", () => {
        const en = translator("en");
        const zh = translator("zh");

        expect(en("navHome")).toBe("Home");
        expect(zh("navHome")).toBe("概览");
        expect(en("penVia", { pen: "VMulti" })).toBe("pen via VMulti");
        expect(zh("penVia", { pen: "VMulti" })).toBe("笔：VMulti");
    });

    it("preserves missing placeholders and falls back cleanly for unknown keys/locales", () => {
        const en = translator("en");
        const fallback = translator("fr");

        expect(en("penVia", {})).toBe("pen via {pen}");
        expect(en("nonexistentKey")).toBe("nonexistentKey");
        expect(fallback("navHome")).toBe("Home");
    });
});
