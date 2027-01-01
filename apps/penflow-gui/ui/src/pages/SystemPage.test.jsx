import { describe, it, expect, vi, beforeEach } from "vitest";
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import pkg from "../../package.json";
import { SystemPage } from "./SystemPage.jsx";
import { translator } from "../lib/i18n.js";
import { useStyles } from "../styles/appStyles.js";
import { renderWithFluent } from "../test/testUtils.jsx";
import { makeGpuAdapters, makeSettings } from "../test/fixtures.js";

const tEn = translator("en");

function renderSystem({ settings = makeSettings(), elevated = false } = {}) {
    const updateSystemSetting = vi.fn();
    const gpuAdapters = makeGpuAdapters();

    function Harness() {
        const styles = useStyles();
        return (
            <SystemPage
                ctx={{
                    t: tEn,
                    styles,
                    settings,
                    updateSystemSetting,
                    gpuAdapters,
                    elevated,
                }}
            />
        );
    }

    renderWithFluent(<Harness />);
    return { updateSystemSetting };
}

describe("SystemPage", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        invoke.mockResolvedValue(undefined);
    });

    it("selects an Extend display GPU and resets back to Automatic", async () => {
        const user = userEvent.setup();
        const { updateSystemSetting } = renderSystem({
            settings: makeSettings({ vdd_gpu: null }),
        });

        await user.click(screen.getByRole("combobox", { name: tEn("vddGpu") }));
        await user.click(
            screen.getByRole("option", {
                name: `Intel(R) UHD Graphics (${tEn("gpuIntegratedTag")})`,
            }),
        );
        expect(updateSystemSetting).toHaveBeenCalledWith("vdd_gpu", "Intel(R) UHD Graphics");
    });

    it("renders a disconnected option when saved vdd_gpu is absent and allows switching to Automatic", async () => {
        const user = userEvent.setup();
        const { updateSystemSetting } = renderSystem({
            settings: makeSettings({ vdd_gpu: "External RTX 4090" }),
        });

        const combo = screen.getByRole("combobox", { name: tEn("vddGpu") });
        expect(combo).toHaveTextContent(tEn("gpuDisconnected", { name: "External RTX 4090" }));

        await user.click(combo);
        await user.click(screen.getByRole("option", { name: tEn("vddGpuAuto") }));
        expect(updateSystemSetting).toHaveBeenCalledWith("vdd_gpu", null);
    });

    it("toggles autostart, run_as_admin, and hud_enabled via updateSystemSetting", async () => {
        const user = userEvent.setup();
        const { updateSystemSetting } = renderSystem({
            settings: makeSettings({
                autostart: false,
                run_as_admin: false,
                hud_enabled: true,
            }),
            elevated: false,
        });

        expect(screen.getByText(tEn("runAsAdminDesc", { now: tEn("unelevatedNow") }))).toBeInTheDocument();

        await user.click(screen.getByRole("switch", { name: tEn("autostart") }));
        await user.click(screen.getByRole("switch", { name: tEn("runAsAdmin") }));
        await user.click(screen.getByRole("switch", { name: tEn("hud") }));

        expect(updateSystemSetting).toHaveBeenNthCalledWith(1, "autostart", true);
        expect(updateSystemSetting).toHaveBeenNthCalledWith(2, "run_as_admin", true);
        expect(updateSystemSetting).toHaveBeenNthCalledWith(3, "hud_enabled", false);
    });

    it("reflects elevated status and updates language and theme dropdowns", async () => {
        const user = userEvent.setup();
        const { updateSystemSetting } = renderSystem({
            settings: makeSettings({ language: "en", theme: "system" }),
            elevated: true,
        });

        expect(screen.getByText(tEn("runAsAdminDesc", { now: tEn("elevatedNow") }))).toBeInTheDocument();

        await user.click(screen.getByRole("combobox", { name: tEn("language") }));
        await user.click(screen.getByRole("option", { name: "简体中文" }));
        expect(updateSystemSetting).toHaveBeenCalledWith("language", "zh");

        await user.click(screen.getByRole("combobox", { name: tEn("theme") }));
        await user.click(screen.getByRole("option", { name: tEn("themeDark") }));
        expect(updateSystemSetting).toHaveBeenCalledWith("theme", "dark");
    });

    it("shows package version and invokes open_log_folder on Open logs click", async () => {
        const user = userEvent.setup();
        renderSystem();

        expect(screen.getByText(`Penflow ${pkg.version}`)).toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("openLogs") }));
        expect(invoke).toHaveBeenCalledWith("open_log_folder");
    });
});
