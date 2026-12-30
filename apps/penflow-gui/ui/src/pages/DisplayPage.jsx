import { useState } from "react";
import { Dropdown, Option } from "@fluentui/react-components";
import {
    DEFAULT_RESOLUTION,
    MIN_VDD_WIDTH,
    MIN_VDD_HEIGHT,
    MAX_VDD_WIDTH,
    MAX_VDD_HEIGHT,
    PRIMARY_MONITOR_SENTINEL,
    RESOLUTION_PRESETS,
    MIN_FPS,
    MAX_FPS,
    FPS_PRESETS,
    MIN_BITRATE_MBPS,
    MAX_BITRATE_MBPS,
    BITRATE_PRESETS,
    topologyOptions,
    bpsToMbps,
    clampEven,
    presetLabel,
    resolutionKey,
    normalizeDuplicateResolution,
    duplicateResolutionKey,
    stripDevicePrefix,
    findMonitorByDevice,
    formatMonitorChoice,
    resolveSelectedMonitorLabel,
} from "../lib/helpers.js";
import {
    Segmented,
    Row,
    SwitchRow,
    SliderCombobox,
    ResolutionDropdown,
    CustomResolutionRow,
} from "../components/Controls.jsx";

export function DisplayPage({ ctx }) {
    const {
        t, styles, status, settings, setSettings, monitors,
        onSelectTopology, onToggleDisableTouch,
    } = ctx;
    const topology = settings.topology ?? "extend";
    const isExtend = topology === "extend";
    const isDuplicate = topology === "duplicate";
    const isPenOnly = topology === "pen_only";

    const dupRes = normalizeDuplicateResolution(settings.duplicate_resolution);
    const matchedDupKey = duplicateResolutionKey(dupRes);

    const res = settings.vdd_resolution ?? DEFAULT_RESOLUTION;
    const matchedResKey = resolutionKey(res);
    const [customRes, setCustomRes] = useState(() => matchedResKey === "custom");
    const resKey = customRes ? "custom" : matchedResKey;
    const resPreset = RESOLUTION_PRESETS.find((p) => p.key === resKey);
    const resLabel = resPreset ? presetLabel(resPreset, t) : t("custom");
    const setRes = (next) =>
        setSettings((prev) => (prev ? { ...prev, vdd_resolution: next } : prev));

    const [customDupRes, setCustomDupRes] = useState(() => matchedDupKey === "custom");
    const dupKey = customDupRes && dupRes.mode === "fixed" ? "custom" : matchedDupKey;
    const dupPreset = RESOLUTION_PRESETS.find((p) => p.key === dupKey);
    const dupLabel = dupKey === "auto_match_extend"
        ? t("dupResAutoMatchExtend")
        : dupKey === "auto_native"
            ? t("dupResAutoNative")
            : dupPreset
                ? presetLabel(dupPreset, t)
                : t("custom");
    const setDupRes = (next) =>
        setSettings((prev) => (prev ? { ...prev, duplicate_resolution: next } : prev));

    const seedCustomDupDims = () => {
        if (dupRes.mode === "fixed") return { width: dupRes.width, height: dupRes.height };
        if (
            dupRes.mode === "native" &&
            status?.state === "connected" &&
            status.device_width >= MIN_VDD_WIDTH &&
            status.device_height >= MIN_VDD_HEIGHT
        ) {
            return {
                width: clampEven(status.device_width, MIN_VDD_WIDTH, MAX_VDD_WIDTH),
                height: clampEven(status.device_height, MIN_VDD_HEIGHT, MAX_VDD_HEIGHT),
            };
        }
        return { width: res.width, height: res.height };
    };

    const matchedMonitor = findMonitorByDevice(settings.target_monitor, monitors);
    const hasDisconnectedMonitor = !!settings.target_monitor && !matchedMonitor;
    const selectedMonitorValue = settings.target_monitor
        ? (matchedMonitor ? matchedMonitor.device_name : settings.target_monitor)
        : PRIMARY_MONITOR_SENTINEL;
    const selectedMonitorLabel = resolveSelectedMonitorLabel(settings.target_monitor, monitors, t);

    const mbps = bpsToMbps(settings.bitrate_bps);
    const modeOptions = topologyOptions(t);

    return (
        <>
            {ctx.banners}
            <section className={styles.card}>
                <Row title={t("mode")} styles={styles}>
                    <Segmented
                        label={t("mode")}
                        value={topology}
                        options={modeOptions}
                        onChange={onSelectTopology}
                        styles={styles}
                    />
                </Row>
                {!isExtend && (
                    <Row title={t("targetMonitor")} desc={isDuplicate ? t("duplicateNote") : undefined} styles={styles}>
                        <Dropdown
                            aria-label={t("targetMonitor")}
                            className={styles.resDropdown}
                            value={selectedMonitorLabel}
                            selectedOptions={[selectedMonitorValue]}
                            onOptionSelect={(_, d) => {
                                const next = d.optionValue === PRIMARY_MONITOR_SENTINEL
                                    ? null
                                    : d.optionValue;
                                setSettings((prev) =>
                                    prev ? { ...prev, target_monitor: next } : prev,
                                );
                            }}
                        >
                            <Option value={PRIMARY_MONITOR_SENTINEL}>
                                {t("primaryMonitorAuto")}
                            </Option>
                            {monitors.map((m) => (
                                <Option key={m.device_name} value={m.device_name}>
                                    {formatMonitorChoice(m, t)}
                                </Option>
                            ))}
                            {hasDisconnectedMonitor && (
                                <Option value={settings.target_monitor}>
                                    {t("monitorDisconnected", {
                                        name: stripDevicePrefix(settings.target_monitor),
                                    })}
                                </Option>
                            )}
                        </Dropdown>
                    </Row>
                )}
                {isExtend && (
                    <Row title={t("resolution")} styles={styles}>
                        <ResolutionDropdown
                            ariaLabel={t("resolution")}
                            valueLabel={resLabel}
                            selectedKey={resKey}
                            onSelect={(val) => {
                                const p = RESOLUTION_PRESETS.find((x) => x.key === val);
                                if (p) {
                                    setCustomRes(false);
                                    if (p.width !== res.width || p.height !== res.height) {
                                        setRes({ width: p.width, height: p.height });
                                    }
                                } else {
                                    setCustomRes(true);
                                }
                            }}
                            t={t}
                            styles={styles}
                        />
                    </Row>
                )}
                {isExtend && resKey === "custom" && (
                    <CustomResolutionRow
                        width={res.width}
                        height={res.height}
                        onChangeWidth={(width) => setRes({ ...res, width })}
                        onChangeHeight={(height) => setRes({ ...res, height })}
                        t={t}
                        styles={styles}
                    />
                )}
                {isDuplicate && (
                    <Row title={t("duplicateResolution")} desc={t("duplicateResolutionDesc")} styles={styles}>
                        <ResolutionDropdown
                            ariaLabel={t("duplicateResolution")}
                            valueLabel={dupLabel}
                            selectedKey={dupKey}
                            autoOptions={[
                                { value: "auto_match_extend", label: t("dupResAutoMatchExtend") },
                                { value: "auto_native", label: t("dupResAutoNative") },
                            ]}
                            onSelect={(val) => {
                                if (val === "auto_match_extend") {
                                    setCustomDupRes(false);
                                    setDupRes({ mode: "match_extend" });
                                    return;
                                }
                                if (val === "auto_native") {
                                    setCustomDupRes(false);
                                    setDupRes({ mode: "native" });
                                    return;
                                }
                                const p = RESOLUTION_PRESETS.find((x) => x.key === val);
                                if (p) {
                                    setCustomDupRes(false);
                                    setDupRes({ mode: "fixed", width: p.width, height: p.height });
                                } else {
                                    const seed = seedCustomDupDims();
                                    setCustomDupRes(true);
                                    setDupRes({ mode: "fixed", ...seed });
                                }
                            }}
                            t={t}
                            styles={styles}
                        />
                    </Row>
                )}
                {isDuplicate && dupKey === "custom" && dupRes.mode === "fixed" && (
                    <CustomResolutionRow
                        width={dupRes.width}
                        height={dupRes.height}
                        onChangeWidth={(width) => setDupRes({ mode: "fixed", width, height: dupRes.height })}
                        onChangeHeight={(height) => setDupRes({ mode: "fixed", width: dupRes.width, height })}
                        t={t}
                        styles={styles}
                    />
                )}
                <SwitchRow
                    title={t("blockTouch")}
                    checked={settings.disable_touch === true}
                    onChange={onToggleDisableTouch}
                    styles={styles}
                />
            </section>
            {!isPenOnly && (
                <section className={styles.card}>
                    <Row title={t("fps")} styles={styles}>
                        <SliderCombobox
                            ariaLabel={t("fps")}
                            value={settings.fps}
                            min={MIN_FPS}
                            max={MAX_FPS}
                            step={1}
                            unit="Hz"
                            presets={FPS_PRESETS}
                            onChange={(fps) =>
                                setSettings((prev) => (prev ? { ...prev, fps } : prev))
                            }
                            styles={styles}
                        />
                    </Row>
                    <Row title={t("codec")} desc={t("codecDesc")} styles={styles}>
                        <Segmented
                            label={t("codec")}
                            value={settings.codec}
                            options={[
                                { value: "hevc", label: "HEVC" },
                                { value: "h264", label: "H.264" },
                            ]}
                            onChange={(v) => setSettings((prev) => (prev ? { ...prev, codec: v } : prev))}
                            styles={styles}
                        />
                    </Row>
                    <Row title={t("bitrate")} styles={styles}>
                        <SliderCombobox
                            ariaLabel={t("bitrate")}
                            value={mbps}
                            min={MIN_BITRATE_MBPS}
                            max={MAX_BITRATE_MBPS}
                            step={5}
                            unit="Mbps"
                            presets={BITRATE_PRESETS}
                            onChange={(nextMbps) =>
                                setSettings((prev) =>
                                    prev ? { ...prev, bitrate_bps: nextMbps * 1_000_000 } : prev,
                                )
                            }
                            styles={styles}
                        />
                    </Row>
                </section>
            )}
        </>
    );
}