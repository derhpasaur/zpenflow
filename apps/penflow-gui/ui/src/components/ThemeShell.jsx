import { useEffect, useLayoutEffect, useState, useCallback, useMemo, useRef } from "react";
import { FluentProvider } from "@fluentui/react-components";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import App from "../App.jsx";
import { buildFluentTheme } from "../styles/theme.js";

export const THEME_STORAGE_KEY = "penflow-theme";
export const ACCENT_STORAGE_KEY = "penflow-accent";

export function readStoredTheme() {
    try {
        const v = window.localStorage.getItem(THEME_STORAGE_KEY);
        if (v === "system" || v === "light" || v === "dark") return v;
    } catch {
        /* ignore */
    }
    return "system";
}

export function normalizeAccentHex(v) {
    if (typeof v !== "string") return null;
    const trimmed = v.trim();
    return /^#[0-9a-f]{6}$/i.test(trimmed) ? trimmed.toLowerCase() : null;
}

export function readStoredAccent() {
    try {
        return normalizeAccentHex(window.localStorage.getItem(ACCENT_STORAGE_KEY));
    } catch {
        /* ignore */
    }
    return null;
}

export function resolveTheme(pref, systemIsDark) {
    if (pref === "light" || pref === "dark") return pref;
    return systemIsDark ? "dark" : "light";
}

export default function ThemeShell() {
    const [themePref, setThemePref] = useState(readStoredTheme);
    const themePrefRef = useRef(themePref);
    const [accentHex, setAccentHex] = useState(readStoredAccent);
    const [systemIsDark, setSystemIsDark] = useState(() => {
        if (typeof window !== "undefined" && window.matchMedia) {
            return window.matchMedia("(prefers-color-scheme: dark)").matches;
        }
        return true;
    });

    const handleThemeChange = useCallback((next) => {
        const normalized = next === "light" || next === "dark" ? next : "system";
        themePrefRef.current = normalized;
        setThemePref(normalized);
        try {
            window.localStorage.setItem(THEME_STORAGE_KEY, normalized);
        } catch {
            /* ignore */
        }
        if (normalized === "system") {
            invoke("system_theme_is_dark")
                .then((isDark) => {
                    if (themePrefRef.current === "system" && typeof isDark === "boolean") {
                        setSystemIsDark(isDark);
                    }
                })
                .catch(() => {});
        }
    }, []);

    const applyAccent = useCallback((raw) => {
        const normalized = normalizeAccentHex(raw);
        setAccentHex(normalized);
        try {
            if (normalized) {
                window.localStorage.setItem(ACCENT_STORAGE_KEY, normalized);
            } else {
                window.localStorage.removeItem(ACCENT_STORAGE_KEY);
            }
        } catch {
            /* ignore */
        }
    }, []);

    useEffect(() => {
        let alive = true;

        invoke("system_theme_is_dark")
            .then((isDark) => {
                if (alive && typeof isDark === "boolean") setSystemIsDark(isDark);
            })
            .catch(() => {});

        invoke("system_accent_color")
            .then((hex) => {
                if (alive) applyAccent(hex);
            })
            .catch(() => {});

        const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
        const onMqChange = (e) => {
            // When the app forces Light/Dark, WebView2 overrides prefers-color-scheme,
            // so only trust matchMedia while following the OS theme.
            if (themePrefRef.current === "system") {
                setSystemIsDark(e.matches);
            }
        };
        mq?.addEventListener?.("change", onMqChange);

        const unlistenThemeP = listen("system-theme-changed", (ev) => {
            if (alive && typeof ev.payload === "boolean") setSystemIsDark(ev.payload);
        });
        const unlistenAccentP = listen("system-accent-changed", (ev) => {
            if (alive) applyAccent(ev.payload);
        });

        return () => {
            alive = false;
            mq?.removeEventListener?.("change", onMqChange);
            unlistenThemeP.then((fn) => fn()).catch(() => {});
            unlistenAccentP.then((fn) => fn()).catch(() => {});
        };
    }, [applyAccent]);

    const resolved = resolveTheme(themePref, systemIsDark);
    const fluentTheme = useMemo(
        () => buildFluentTheme(resolved === "dark", accentHex),
        [resolved, accentHex],
    );

    useLayoutEffect(() => {
        document.documentElement.dataset.theme = resolved;
        document.documentElement.style.colorScheme = resolved;
    }, [resolved]);

    return (
        <FluentProvider
            theme={fluentTheme}
            style={{
                backgroundColor: `var(--pf-window-bg, ${fluentTheme.colorNeutralBackground1})`,
                height: "100%",
            }}
        >
            <App onThemeChange={handleThemeChange} />
        </FluentProvider>
    );
}
