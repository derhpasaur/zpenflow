import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { screen, waitFor, act, fireEvent } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import App from "./App.jsx";
import { translator } from "./lib/i18n.js";
import { renderWithFluent } from "./test/testUtils.jsx";
import { makeSettings, makeMonitors, makeGpuAdapters, createDeferred } from "./test/fixtures.js";

const tEn = translator("en");

function setupTauriMock(options = {}) {
    let currentStatus = options.status ?? { state: "stopped" };
    let vddInstalled = options.vddInstalled ?? true;
    let vmultiInstalled = options.vmultiInstalled ?? true;
    const listeners = new Map();
    const handlers = {
        system_language_is_chinese: () => false,
        get_settings: () => makeSettings(options.settings),
        set_window_theme: () => undefined,
        is_elevated: () => options.elevated ?? false,
        get_status: () => currentStatus,
        is_vdd_installed: () => vddInstalled,
        is_vmulti_installed: () => vmultiInstalled,
        vmulti_other_driver: () => options.vmultiOther ?? "",
        list_monitors: () => options.monitors ?? makeMonitors(),
        list_gpu_adapters: () => options.gpuAdapters ?? makeGpuAdapters(),
        save_settings: () => undefined,
        set_topology: () => undefined,
        start_service: () => undefined,
        stop_service: () => undefined,
        install_vdd: () => {
            vddInstalled = true;
        },
        install_vmulti: () => {
            vmultiInstalled = true;
        },
        preview_pressure_curve: () => undefined,
        preview_tilt_sensitivity: () => undefined,
        relaunch_as_admin: () => undefined,
        ...options.handlers,
    };

    invoke.mockImplementation(async (cmd, args) => {
        if (cmd in handlers) return await handlers[cmd](args);
        throw new Error(`Unexpected invoke: ${cmd}`);
    });

    listen.mockImplementation(async (eventName, cb) => {
        if (!listeners.has(eventName)) listeners.set(eventName, new Set());
        listeners.get(eventName).add(cb);
        return () => {
            listeners.get(eventName)?.delete(cb);
        };
    });

    return {
        emit(eventName, payload) {
            for (const cb of listeners.get(eventName) ?? []) {
                cb({ payload });
            }
        },
        setStatus(next) {
            currentStatus = next;
        },
        hasListener(eventName) {
            return (listeners.get(eventName)?.size ?? 0) > 0;
        },
    };
}

function invokeCallsFor(command) {
    return invoke.mock.calls.filter(([cmd]) => cmd === command);
}

describe("App integration", () => {
    beforeEach(() => {
        vi.clearAllMocks();
    });

    afterEach(() => {
        vi.useRealTimers();
    });

    it("shows load error when get_settings fails and recovers on Retry", async () => {
        const user = userEvent.setup();
        let attempt = 0;
        setupTauriMock({
            handlers: {
                get_settings: () => {
                    attempt += 1;
                    if (attempt === 1) throw new Error("config corrupted");
                    return makeSettings();
                },
            },
        });

        const onThemeChange = vi.fn();
        renderWithFluent(<App onThemeChange={onThemeChange} />);

        expect(await screen.findByText(tEn("errorTitle"))).toBeInTheDocument();
        expect(screen.getByText(tEn("loadFailed", { error: "Error: config corrupted" }))).toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("retry") }));

        expect(await screen.findByRole("heading", { name: tEn("navHome") })).toBeInTheDocument();
        expect(onThemeChange).toHaveBeenCalledWith("system");
    });

    it("ignores settings-changed events arriving before get_settings resolves, then applies later ones without saving", async () => {
        const deferredSettings = createDeferred();
        const tauri = setupTauriMock({
            handlers: {
                get_settings: () => deferredSettings.promise,
            },
        });

        renderWithFluent(<App />);
        expect(screen.getByText(tEn("loading"))).toBeInTheDocument();

        await waitFor(() => {
            expect(tauri.hasListener("settings-changed")).toBe(true);
        });

        // Early event while settings is still null must be ignored safely.
        await act(async () => {
            tauri.emit("settings-changed", { topology: "duplicate" });
        });
        expect(screen.getByText(tEn("loading"))).toBeInTheDocument();

        await act(async () => {
            deferredSettings.resolve(makeSettings({ topology: "extend" }));
        });

        expect(await screen.findByRole("heading", { name: tEn("navHome") })).toBeInTheDocument();
        expect(screen.getByRole("radio", { name: tEn("extend") })).toHaveAttribute("aria-checked", "true");

        // Post-load event updates topology live without triggering save_settings.
        await act(async () => {
            tauri.emit("settings-changed", { topology: "pen_only" });
        });
        expect(screen.getByRole("radio", { name: tEn("penOnly") })).toHaveAttribute("aria-checked", "true");
        expect(invokeCallsFor("save_settings")).toHaveLength(0);
    });

    it("debounces non-topology edits by 400 ms and coalesces rapid changes into one save_settings call", async () => {
        const user = userEvent.setup();
        setupTauriMock();

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });

        await user.click(screen.getByRole("button", { name: tEn("navDisplay") }));
        await screen.findByRole("heading", { name: tEn("navDisplay") });

        vi.useFakeTimers();

        fireEvent.click(screen.getByRole("radio", { name: "H.264" }));
        await act(async () => {
            await vi.advanceTimersByTimeAsync(250);
        });
        expect(invokeCallsFor("save_settings")).toHaveLength(0);

        // Another edit resets the 400 ms debounce timer.
        fireEvent.change(screen.getByRole("slider", { name: tEn("fps") }), {
            target: { value: "90" },
        });
        await act(async () => {
            await vi.advanceTimersByTimeAsync(399);
        });
        expect(invokeCallsFor("save_settings")).toHaveLength(0);

        await act(async () => {
            await vi.advanceTimersByTimeAsync(1);
        });
        const saves = invokeCallsFor("save_settings");
        expect(saves).toHaveLength(1);
        expect(saves[0][1].new).toMatchObject({ codec: "h264", fps: 90 });
        expect(screen.getByText(tEn("saved"))).toBeInTheDocument();
    });

    it("switches topology immediately via set_topology and rolls back on failure", async () => {
        const user = userEvent.setup();
        setupTauriMock({
            handlers: {
                set_topology: ({ mode }) => {
                    if (mode === "pen_only") throw new Error("Win+P unavailable");
                },
            },
        });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });

        await user.click(screen.getByRole("radio", { name: tEn("duplicate") }));
        await waitFor(() => {
            expect(invokeCallsFor("set_topology")).toEqual([["set_topology", { mode: "duplicate" }]]);
        });
        expect(screen.getByRole("radio", { name: tEn("duplicate") })).toHaveAttribute("aria-checked", "true");

        await user.click(screen.getByRole("radio", { name: tEn("penOnly") }));
        expect(await screen.findByRole("alert")).toHaveTextContent("Win+P unavailable");
        expect(screen.getByRole("radio", { name: tEn("duplicate") })).toHaveAttribute("aria-checked", "true");
        expect(invokeCallsFor("save_settings")).toHaveLength(0);
    });

    it("rolls back discrete toggle switches when save_settings fails", async () => {
        const user = userEvent.setup();
        setupTauriMock({
            handlers: {
                save_settings: () => {
                    throw new Error("permission denied");
                },
            },
        });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });

        const touchSwitch = screen.getByRole("switch", { name: tEn("blockTouch") });
        expect(touchSwitch).not.toBeChecked();

        await user.click(touchSwitch);

        expect(await screen.findByRole("alert")).toHaveTextContent("permission denied");
        expect(touchSwitch).not.toBeChecked();
    });

    it("shows the session dirty banner on supported pages while connected and clears it after Apply & Reconnect", async () => {
        const user = userEvent.setup();
        const connectedStatus = {
            state: "connected",
            device_width: 2880,
            device_height: 1800,
            peer: "192.168.1.10:5000",
            pen: "VMulti",
        };
        setupTauriMock({ status: connectedStatus });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });
        await waitFor(() => {
            expect(screen.getByText(tEn("heroConnected"))).toBeInTheDocument();
        });
        expect(screen.queryByText(tEn("sessionDirtyBanner"))).not.toBeInTheDocument();

        // Edit a session-scoped parameter on DisplayPage.
        await user.click(screen.getByRole("button", { name: tEn("navDisplay") }));
        await user.click(screen.getByRole("radio", { name: "H.264" }));

        expect(await screen.findByText(tEn("sessionDirtyBanner"))).toBeInTheDocument();

        // Dirty bar is hidden on PenPage, then shown again on DisplayPage.
        await user.click(screen.getByRole("button", { name: tEn("navPen") }));
        expect(screen.queryByText(tEn("sessionDirtyBanner"))).not.toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("navDisplay") }));
        expect(screen.getByText(tEn("sessionDirtyBanner"))).toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("applyAndReconnect") }));

        await waitFor(() => {
            expect(invokeCallsFor("stop_service")).toHaveLength(1);
            expect(invokeCallsFor("start_service")).toHaveLength(1);
        });
        expect(invokeCallsFor("save_settings")).toHaveLength(1);
        expect(invokeCallsFor("save_settings")[0][1].new.codec).toBe("h264");
        expect(screen.queryByText(tEn("sessionDirtyBanner"))).not.toBeInTheDocument();
    });

    it("keeps the dirty banner visible if a session connects before a debounced edit has been persisted", async () => {
        const user = userEvent.setup();
        const tauri = setupTauriMock({ status: { state: "stopped" } });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });
        await user.click(screen.getByRole("button", { name: tEn("navDisplay") }));
        await screen.findByRole("heading", { name: tEn("navDisplay") });

        vi.useFakeTimers();

        // Edit codec but do not let the 400 ms auto-save fire yet.
        fireEvent.click(screen.getByRole("radio", { name: "H.264" }));
        expect(invokeCallsFor("save_settings")).toHaveLength(0);

        await act(async () => {
            tauri.emit("service-state", {
                state: "connected",
                device_width: 2560,
                device_height: 1600,
                peer: "10.0.0.5:5000",
                pen: "VMulti",
            });
        });

        expect(screen.getByText(tEn("sessionDirtyBanner"))).toBeInTheDocument();
    });

    it("shows the dirty bar when changing Extend display GPU in Extend mode, but not in Duplicate mode", async () => {
        const user = userEvent.setup();
        const connectedStatus = {
            state: "connected",
            device_width: 2880,
            device_height: 1800,
            peer: "192.168.1.10:5000",
            pen: "VMulti",
        };

        setupTauriMock({
            status: connectedStatus,
            settings: { topology: "extend", vdd_gpu: null },
        });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });

        await user.click(screen.getByRole("button", { name: tEn("navSystem") }));
        await screen.findByRole("heading", { name: tEn("navSystem") });

        await user.click(screen.getByRole("combobox", { name: tEn("vddGpu") }));
        await user.click(
            screen.getByRole("option", {
                name: `Intel(R) UHD Graphics (${tEn("gpuIntegratedTag")})`,
            }),
        );

        expect(await screen.findByText(tEn("sessionDirtyBanner"))).toBeInTheDocument();
        expect(invokeCallsFor("save_settings")).toHaveLength(1);
        expect(invokeCallsFor("save_settings")[0][1].new.vdd_gpu).toBe("Intel(R) UHD Graphics");
    });

    it("does not trigger a spurious dirty bar when switching between Extend and Duplicate with a saved GPU", async () => {
        const user = userEvent.setup();
        const connectedStatus = {
            state: "connected",
            device_width: 2880,
            device_height: 1800,
            peer: "192.168.1.10:5000",
            pen: "VMulti",
        };

        setupTauriMock({
            status: connectedStatus,
            settings: { topology: "extend", vdd_gpu: "Intel(R) UHD Graphics" },
        });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });

        await user.click(screen.getByRole("radio", { name: tEn("duplicate") }));
        await waitFor(() => {
            expect(invokeCallsFor("set_topology")).toEqual([["set_topology", { mode: "duplicate" }]]);
        });
        expect(screen.queryByText(tEn("sessionDirtyBanner"))).not.toBeInTheDocument();

        // Changing GPU while connected in Duplicate saves quietly with no dirty bar.
        await user.click(screen.getByRole("button", { name: tEn("navSystem") }));
        await screen.findByRole("heading", { name: tEn("navSystem") });
        await user.click(screen.getByRole("combobox", { name: tEn("vddGpu") }));
        await user.click(screen.getByRole("option", { name: tEn("vddGpuAuto") }));

        await waitFor(() => {
            expect(invokeCallsFor("save_settings")).toHaveLength(1);
        });
        expect(screen.queryByText(tEn("sessionDirtyBanner"))).not.toBeInTheDocument();
    });

    it("flushes pending unsaved edits before starting the service on Resume", async () => {
        const user = userEvent.setup();
        setupTauriMock({ status: { state: "stopped" } });

        renderWithFluent(<App />);
        await screen.findByRole("heading", { name: tEn("navHome") });

        await user.click(screen.getByRole("button", { name: tEn("navDisplay") }));
        await screen.findByRole("heading", { name: tEn("navDisplay") });

        vi.useFakeTimers();
        fireEvent.click(screen.getByRole("radio", { name: "H.264" }));
        fireEvent.click(screen.getByRole("button", { name: tEn("navHome") }));

        expect(invokeCallsFor("save_settings")).toHaveLength(0);

        await act(async () => {
            fireEvent.click(screen.getByRole("button", { name: tEn("resume") }));
            await Promise.resolve();
        });

        const callOrder = invoke.mock.calls
            .map(([cmd]) => cmd)
            .filter((cmd) => cmd === "save_settings" || cmd === "start_service");
        expect(callOrder).toEqual(["save_settings", "start_service"]);
    });

    it("migrates legacy inline macro bindings on startup and renders driver install recovery", async () => {
        const user = userEvent.setup();
        setupTauriMock({
            vddInstalled: false,
            settings: {
                macros: [],
                bindings: {
                    button_0: {
                        kind: "macro",
                        steps: [{ kind: "key_tap", key: "Ctrl+Z" }],
                    },
                    button_1: { kind: "barrel" },
                    button_2: { kind: "none" },
                },
            },
        });

        renderWithFluent(<App />);
        expect(await screen.findByText(tEn("vddMissing"))).toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: tEn("install") }));
        await waitFor(() => {
            expect(invokeCallsFor("install_vdd")).toHaveLength(1);
            expect(screen.queryByText(tEn("vddMissing"))).not.toBeInTheDocument();
        });
        expect(screen.getByText(tEn("vddOk"))).toBeInTheDocument();

        // Verify legacy inline macro was migrated into the Macros list.
        await user.click(screen.getByRole("button", { name: tEn("navMacros") }));
        expect(await screen.findByDisplayValue("Macro 1")).toBeInTheDocument();
    });
});
