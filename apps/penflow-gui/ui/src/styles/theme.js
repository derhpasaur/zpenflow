import { createDarkTheme, createLightTheme, webDarkTheme, webLightTheme } from "@fluentui/react-components";

function parseHexColor(hex) {
    if (typeof hex !== "string") return null;
    const m = /^#?([0-9a-f]{6})$/i.exec(hex.trim());
    if (!m) return null;
    const n = parseInt(m[1], 16);
    return {
        r: (n >> 16) & 0xff,
        g: (n >> 8) & 0xff,
        b: n & 0xff,
    };
}

function toHex(r, g, b) {
    const c = (v) =>
        Math.max(0, Math.min(255, Math.round(v)))
            .toString(16)
            .padStart(2, "0");
    return `#${c(r)}${c(g)}${c(b)}`;
}

function mixRgb(base, target, amount) {
    return toHex(
        base.r + (target.r - base.r) * amount,
        base.g + (target.g - base.g) * amount,
        base.b + (target.b - base.b) * amount,
    );
}

/**
 * Build a 16-stop Fluent UI v9 BrandVariants ramp from a Windows #RRGGBB accent.
 * Stop 80 preserves the exact Windows accent color; darker stops (10..70) feed
 * Light-mode hover states and Dark-mode tinted surfaces; lighter stops (90..160)
 * feed Dark-mode foregrounds/strokes and Light-mode tinted surfaces.
 */
export function buildBrandRamp(accentHex) {
    const base = parseHexColor(accentHex);
    if (!base) return null;

    const black = { r: 0, g: 0, b: 0 };
    const white = { r: 255, g: 255, b: 255 };

    return {
        10: mixRgb(base, black, 0.85),
        20: mixRgb(base, black, 0.74),
        30: mixRgb(base, black, 0.62),
        40: mixRgb(base, black, 0.5),
        50: mixRgb(base, black, 0.37),
        60: mixRgb(base, black, 0.24),
        70: mixRgb(base, black, 0.12),
        80: toHex(base.r, base.g, base.b),
        90: mixRgb(base, white, 0.14),
        100: mixRgb(base, white, 0.28),
        110: mixRgb(base, white, 0.42),
        120: mixRgb(base, white, 0.56),
        130: mixRgb(base, white, 0.7),
        140: mixRgb(base, white, 0.8),
        150: mixRgb(base, white, 0.88),
        160: mixRgb(base, white, 0.94),
    };
}

export function buildFluentTheme(dark, accentHex) {
    const ramp = buildBrandRamp(accentHex);
    if (!ramp) {
        return dark ? webDarkTheme : webLightTheme;
    }
    return dark ? createDarkTheme(ramp) : createLightTheme(ramp);
}
