import { useState } from "react";
import { describe, it, expect, vi } from "vitest";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { DisplayPage } from "./DisplayPage.jsx";
import { translator } from "../lib/i18n.js";
import { useStyles } from "../styles/appStyles.js";
import { renderWithFluent } from "../test/testUtils.jsx";
import { makeSettings, makeMonitors } from "../test/fixtures.js";

const tEn = translator("en");

function renderDisplay({
    initialSettings = makeSettings(),
    status = { state: "stopped" },
    monitors = makeMonitors(),
} = {}) {
    const latest = { settings: initialSettings };
    const onSelectTopology = vi.fn();
    const onToggleDisableTouch = vi.fn();

    function Harness() {
        const styles = useStyles();
        const [settings, setSettings] = useState(initialSettings);
        latest.settings = settings;
        const ctx = {
            t: tEn,
            styles,
            status,
            settings,
            setSettings,
            monitors,
            onSelectTopology,
            onToggleDisableTouch,
            banners: null,
        };
        return <DisplayPage ctx={ctx} />;
    }

    renderWithFluent(<Harness />);
    return { latest, onSelectTopology, onToggleDisableTouch };
}

describe("DisplayPage", () => {
    it("shows Extend resolution controls, switches presets, and reveals custom SpinButtons", async () => {
        const user = userEvent.setup();
        const { latest } = renderDisplay({
            initialSettings: makeSettings({
                topology: "extend",
                vdd_resolution: { width: 2880, height: 1800 },
            }),
        });

        expect(screen.queryByRole("combobox", { name: tEn("targetMonitor") })).not.toBeInTheDocument();
        expect(
            screen.queryByRole("combobox", { name: tEn("duplicateResolution") }),
        ).not.toBeInTheDocument();

        const resDropdown = screen.getByRole("combobox", { name: tEn("resolution") });
        await user.click(resDropdown);
        await user.click(screen.getByRole("option", { name: "2560×1600" }));
        expect(latest.settings.vdd_resolution).toEqual({ width: 2560, height: 1600 });

        await user.click(resDropdown);
        await user.click(screen.getByRole("option", { name: tEn("custom") }));

        const widthSpin = screen.getByRole("spinbutton", { name: tEn("width") });
        const heightSpin = screen.getByRole("spinbutton", { name: tEn("height") });
        expect(widthSpin).toHaveValue("2560");
        expect(heightSpin).toHaveValue("1600");

        await user.clear(widthSpin);
        await user.type(widthSpin, "2001{Enter}");
        expect(latest.settings.vdd_resolution).toEqual({ width: 2002, height: 1600 });
    });

    it("shows Target monitor with disconnected fallback and seeds even custom dimensions from connected native device in Duplicate mode", async () => {
        const user = userEvent.setup();
        const { latest } = renderDisplay({
            status: { state: "connected", device_width: 2801, device_height: 1751 },
            initialSettings: makeSettings({
                topology: "duplicate",
                target_monitor: "\\\\.\\DISPLAY9",
                duplicate_resolution: { mode: "native" },
            }),
        });

        expect(screen.queryByRole("combobox", { name: tEn("resolution") })).not.toBeInTheDocument();

        const monitorDropdown = screen.getByRole("combobox", { name: tEn("targetMonitor") });
        expect(monitorDropdown).toHaveTextContent(
            tEn("monitorDisconnected", { name: "DISPLAY9" }),
        );

        await user.click(monitorDropdown);
        await user.click(screen.getByRole("option", { name: /DISPLAY2 · 1920×1080/ }));
        expect(latest.settings.target_monitor).toBe("\\\\.\\DISPLAY2");

        await user.click(monitorDropdown);
        await user.click(screen.getByRole("option", { name: tEn("primaryMonitorAuto") }));
        expect(latest.settings.target_monitor).toBeNull();

        // Choosing Custom while duplicate_resolution is native seeds from device_width/height rounded up to even.
        const dupDropdown = screen.getByRole("combobox", { name: tEn("duplicateResolution") });
        await user.click(dupDropdown);
        await user.click(screen.getByRole("option", { name: tEn("custom") }));

        expect(latest.settings.duplicate_resolution).toEqual({
            mode: "fixed",
            width: 2802,
            height: 1752,
        });
        expect(screen.getByRole("spinbutton", { name: tEn("width") })).toHaveValue("2802");
        expect(screen.getByRole("spinbutton", { name: tEn("height") })).toHaveValue("1752");
    });

    it("hides resolution and video cards in Pen only mode while keeping Target monitor and touch switch", async () => {
        const user = userEvent.setup();
        const { onToggleDisableTouch } = renderDisplay({
            initialSettings: makeSettings({ topology: "pen_only", disable_touch: false }),
        });

        expect(screen.getByRole("combobox", { name: tEn("targetMonitor") })).toBeInTheDocument();
        expect(screen.queryByRole("combobox", { name: tEn("resolution") })).not.toBeInTheDocument();
        expect(
            screen.queryByRole("combobox", { name: tEn("duplicateResolution") }),
        ).not.toBeInTheDocument();
        expect(screen.queryByRole("combobox", { name: tEn("fps") })).not.toBeInTheDocument();
        expect(screen.queryByRole("radiogroup", { name: tEn("codec") })).not.toBeInTheDocument();
        expect(screen.queryByRole("combobox", { name: tEn("bitrate") })).not.toBeInTheDocument();

        await user.click(screen.getByRole("switch", { name: tEn("blockTouch") }));
        expect(onToggleDisableTouch).toHaveBeenCalledWith(true);
    });

    it("updates FPS, Codec, Bitrate, and delegates topology selection", async () => {
        const user = userEvent.setup();
        const { latest, onSelectTopology } = renderDisplay();

        await user.click(screen.getByRole("radio", { name: tEn("duplicate") }));
        expect(onSelectTopology).toHaveBeenCalledWith("duplicate");

        await user.click(screen.getByRole("radio", { name: "H.264" }));
        expect(latest.settings.codec).toBe("h264");

        const fpsInput = screen.getByRole("combobox", { name: tEn("fps") });
        await user.click(fpsInput);
        await user.clear(fpsInput);
        await user.type(fpsInput, "90{Enter}");
        expect(latest.settings.fps).toBe(90);

        const bitrateInput = screen.getByRole("combobox", { name: tEn("bitrate") });
        await user.click(bitrateInput);
        await user.clear(bitrateInput);
        await user.type(bitrateInput, "35 Mbps{Enter}");
        expect(latest.settings.bitrate_bps).toBe(35_000_000);
    });
});