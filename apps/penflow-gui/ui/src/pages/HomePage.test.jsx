import { describe, it, expect, vi } from "vitest";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { HomePage } from "./HomePage.jsx";
import { translator } from "../lib/i18n.js";
import { useStyles } from "../styles/appStyles.js";
import { renderWithFluent } from "../test/testUtils.jsx";
import { makeSettings, makeMonitors } from "../test/fixtures.js";

const tEn = translator("en");

function renderHome(overrides = {}) {
    const callbacks = {
        onToggle: vi.fn(),
        onConnect: vi.fn(),
        onSelectTopology: vi.fn(),
        onToggleDisableTouch: vi.fn(),
    };

    function Harness() {
        const styles = useStyles();
        const ctx = {
            t: tEn,
            styles,
            status: { state: "stopped" },
            settings: makeSettings(),
            monitors: makeMonitors(),
            lastError: "",
            reconnecting: false,
            toggling: false,
            banners: null,
            ...callbacks,
            ...overrides,
        };
        return <HomePage ctx={ctx} />;
    }

    renderWithFluent(<Harness />);
    return callbacks;
}

describe("HomePage", () => {
    it("renders connected hero details, Reconnect and Pause actions, and Extend summary tiles", async () => {
        const user = userEvent.setup();
        const callbacks = renderHome({
            status: {
                state: "connected",
                device_width: 2880,
                device_height: 1800,
                peer: "192.168.1.25:5000",
                pen: "VMulti",
            },
            settings: makeSettings({
                topology: "extend",
                vdd_resolution: { width: 2560, height: 1600 },
                fps: 120,
                codec: "hevc",
                bitrate_bps: 30_000_000,
            }),
        });

        expect(screen.getByText(tEn("heroConnected"))).toBeInTheDocument();
        expect(
            screen.getByText(
                `2880×1800 · 192.168.1.25:5000 · ${tEn("penVia", { pen: "VMulti" })}`,
            ),
        ).toBeInTheDocument();
        expect(screen.getByText("2560×1600 · 120 fps")).toBeInTheDocument();
        expect(screen.getByText("HEVC · 30 Mbps")).toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("reconnect") }));
        await user.click(screen.getByRole("button", { name: tEn("pause") }));
        expect(callbacks.onConnect).toHaveBeenCalledTimes(1);
        expect(callbacks.onToggle).toHaveBeenCalledTimes(1);
    });

    it("renders Resume when stopped, hides action buttons while preparing, and disables actions while busy", () => {
        const { unmount } = renderWithFluent(
            <HomeHarnessWrapper status={{ state: "stopped" }} />,
        );
        expect(screen.getByRole("button", { name: tEn("resume") })).toBeEnabled();
        expect(screen.queryByRole("button", { name: tEn("reconnect") })).not.toBeInTheDocument();
        unmount();

        renderHome({ status: { state: "preparing" } });
        expect(screen.getByText(tEn("heroPreparing"))).toBeInTheDocument();
        expect(screen.queryByRole("button", { name: tEn("pause") })).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: tEn("resume") })).not.toBeInTheDocument();
    });

    it("disables Reconnect and Pause while reconnecting or toggling", () => {
        renderHome({
            status: { state: "connected", device_width: 1920, device_height: 1080 },
            reconnecting: true,
        });
        expect(screen.getByRole("button", { name: tEn("reconnect") })).toBeDisabled();
        expect(screen.getByRole("button", { name: tEn("pause") })).toBeDisabled();
    });

    it("shows errorTitle when status is error and lastErrorTitle while retrying", () => {
        renderHome({
            status: { state: "error", message: "socket bind failed" },
            lastError: "socket bind failed",
        });
        expect(screen.getByText(tEn("errorTitle"))).toBeInTheDocument();
        expect(screen.getByText("socket bind failed")).toBeInTheDocument();
    });

    it("keeps lastError visible with lastErrorTitle when service moves back to listening", () => {
        renderHome({
            status: { state: "listening" },
            lastError: "ADB tunnel reset",
        });
        expect(screen.getByText(tEn("heroWaiting"))).toBeInTheDocument();
        expect(screen.getByText(tEn("lastErrorTitle"))).toBeInTheDocument();
        expect(screen.getByText("ADB tunnel reset")).toBeInTheDocument();
    });

    it("formats Duplicate and Pen only tiles correctly and wires quick controls", async () => {
        const user = userEvent.setup();
        const dupCallbacks = renderHome({
            status: { state: "connected", device_width: 2200, device_height: 1440 },
            settings: makeSettings({
                topology: "duplicate",
                target_monitor: "\\\\.\\DISPLAY2",
                duplicate_resolution: { mode: "native" },
                fps: 90,
                codec: "h264",
                bitrate_bps: 15_000_000,
                disable_touch: false,
            }),
        });

        expect(screen.getByText("DISPLAY2 (2200×1440) · 90 fps")).toBeInTheDocument();
        expect(screen.getByText("H.264 · 15 Mbps")).toBeInTheDocument();

        await user.click(screen.getByRole("radio", { name: tEn("penOnly") }));
        await user.click(screen.getByRole("switch", { name: tEn("blockTouch") }));
        expect(dupCallbacks.onSelectTopology).toHaveBeenCalledWith("pen_only");
        expect(dupCallbacks.onToggleDisableTouch).toHaveBeenCalledWith(true);
    });

    it("shows Pen only placeholders for video and codec tiles", () => {
        renderHome({
            settings: makeSettings({ topology: "pen_only" }),
        });
        expect(screen.getByText(tEn("penOnlyVideo"))).toBeInTheDocument();
        expect(screen.getByText("—")).toBeInTheDocument();
    });
});

function HomeHarnessWrapper({ status }) {
    const styles = useStyles();
    return (
        <HomePage
            ctx={{
                t: tEn,
                styles,
                status,
                settings: makeSettings(),
                monitors: makeMonitors(),
                lastError: "",
                reconnecting: false,
                toggling: false,
                banners: null,
                onToggle: vi.fn(),
                onConnect: vi.fn(),
                onSelectTopology: vi.fn(),
                onToggleDisableTouch: vi.fn(),
            }}
        />
    );
}