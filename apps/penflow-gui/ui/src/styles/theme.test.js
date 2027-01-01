import { describe, it, expect } from "vitest";
import { webDarkTheme, webLightTheme } from "@fluentui/react-components";
import { buildBrandRamp, buildFluentTheme } from "./theme.js";

describe("buildBrandRamp", () => {
    it("returns null for invalid hex colors", () => {
        expect(buildBrandRamp(null)).toBeNull();
        expect(buildBrandRamp("")).toBeNull();
        expect(buildBrandRamp("#fff")).toBeNull();
        expect(buildBrandRamp("#zzzzzz")).toBeNull();
    });

    it("preserves the exact accent color at stop 80 and spans dark to light", () => {
        const ramp = buildBrandRamp(" #0078D4 ");
        expect(ramp).not.toBeNull();
        expect(ramp[80]).toBe("#0078d4");
        expect(Object.keys(ramp)).toHaveLength(16);
        expect(ramp[10]).not.toBe(ramp[80]);
        expect(ramp[160]).not.toBe(ramp[80]);
    });
});

describe("buildFluentTheme", () => {
    it("falls back to Fluent web themes when no valid accent is provided", () => {
        expect(buildFluentTheme(true, null)).toBe(webDarkTheme);
        expect(buildFluentTheme(false, "invalid")).toBe(webLightTheme);
    });

    it("builds distinct dark and light themes from a valid Windows accent", () => {
        const dark = buildFluentTheme(true, "#0078d4");
        const light = buildFluentTheme(false, "#0078d4");

        expect(dark).not.toBe(webDarkTheme);
        expect(light).not.toBe(webLightTheme);
        expect(dark.colorBrandBackground).not.toBe(light.colorBrandBackground);
    });
});
