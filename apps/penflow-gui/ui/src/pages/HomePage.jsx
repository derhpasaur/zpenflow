import {
    Button,
    MessageBar,
    MessageBarBody,
    MessageBarTitle,
    Spinner,
    Tooltip,
    mergeClasses,
    tokens,
} from "@fluentui/react-components";
import { TabletIcon, ReconnectIcon } from "../components/Icons.jsx";
import {
    DEFAULT_RESOLUTION,
    phase,
    topologyOptions,
    topologyLabel,
    bpsToMbps,
    normalizeDuplicateResolution,
    duplicateResolutionSummary,
    resolveMonitorShortName,
} from "../lib/helpers.js";
import { Segmented, Row, SwitchRow } from "../components/Controls.jsx";

export function HomePage({ ctx }) {
    const {
        t,
        styles,
        status,
        settings,
        monitors,
        lastError,
        reconnecting,
        toggling,
        onToggle,
        onConnect,
        onSelectTopology,
        onToggleDisableTouch,
    } = ctx;
    const ph = phase(status);
    const heroTitle = {
        connected: t("heroConnected"),
        waiting: t("heroWaiting"),
        preparing: t("heroPreparing"),
        connecting: t("heroConnecting"),
        stopped: t("heroStopped"),
        error: t("heroError"),
    }[ph];
    const heroSub = {
        connected: [
            `${status.device_width}×${status.device_height}`,
            status.peer,
            status.pen && t("penVia", { pen: status.pen }),
        ]
            .filter(Boolean)
            .join(" · "),
        waiting: t("subWaiting"),
        preparing: t("subPreparing"),
        connecting: status.peer ?? "",
        stopped: t("subStopped"),
        error: t("subError"),
    }[ph];
    const iconColors = {
        connected: ["var(--pf-hero-ok-bg)", "var(--pf-hero-ok-fg)"],
        error: ["var(--pf-hero-err-bg)", "var(--pf-hero-err-fg)"],
    }[ph] ?? ["var(--pf-icon-idle-bg)", tokens.colorNeutralForeground2];
    const actionable = ph === "connected" || ph === "error" || ph === "waiting" || ph === "stopped";

    const topology = settings.topology ?? "extend";
    const isPenOnly = topology === "pen_only";
    const vddRes = settings.vdd_resolution ?? DEFAULT_RESOLUTION;
    const dupRes = normalizeDuplicateResolution(settings.duplicate_resolution);
    const dupSummary = duplicateResolutionSummary(dupRes, vddRes, status, t);
    const monitorShortName = resolveMonitorShortName(settings.target_monitor, monitors, t);
    const videoSummary = isPenOnly
        ? t("penOnlyVideo")
        : topology === "duplicate"
          ? `${monitorShortName} (${dupSummary}) · ${settings.fps} fps`
          : `${vddRes.width}×${vddRes.height} · ${settings.fps} fps`;
    const codecSummary = isPenOnly
        ? "—"
        : `${settings.codec === "hevc" ? "HEVC" : "H.264"} · ${bpsToMbps(settings.bitrate_bps)} Mbps`;
    const modeOptions = topologyOptions(t);

    return (
        <>
            {ctx.banners}
            <section className={mergeClasses(styles.card, styles.hero)}>
                <div
                    className={styles.heroIcon}
                    style={{ backgroundColor: iconColors[0], color: iconColors[1] }}
                >
                    {ph === "preparing" || ph === "connecting" ? (
                        <Spinner size="small" />
                    ) : (
                        <TabletIcon size={24} />
                    )}
                </div>
                <div className={styles.heroText}>
                    <div className={styles.heroTitle}>{heroTitle}</div>
                    <div className={styles.heroSub} title={heroSub}>
                        {heroSub}
                    </div>
                </div>
                {ph === "connected" && (
                    <Tooltip content={t("reconnectTip")} relationship="description" withArrow>
                        <Button
                            appearance="secondary"
                            icon={reconnecting ? <Spinner size="extra-tiny" /> : <ReconnectIcon />}
                            aria-label={t("reconnect")}
                            disabled={reconnecting || toggling}
                            onClick={onConnect}
                        />
                    </Tooltip>
                )}
                {actionable && (
                    <Button
                        appearance={ph === "stopped" ? "primary" : "secondary"}
                        className={ph !== "stopped" ? styles.pauseBtn : undefined}
                        disabled={toggling || reconnecting}
                        onClick={onToggle}
                    >
                        {ph === "stopped" ? t("resume") : t("pause")}
                    </Button>
                )}
            </section>
            {lastError && (
                <MessageBar intent="error">
                    <MessageBarBody>
                        <MessageBarTitle>
                            {status.state === "error" ? t("errorTitle") : t("lastErrorTitle")}
                        </MessageBarTitle>
                        <span className={styles.wrap}>{lastError}</span>
                    </MessageBarBody>
                </MessageBar>
            )}
            <div className={styles.tiles}>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileMode")}</div>
                    <div className={styles.tileValue}>{topologyLabel(topology, t)}</div>
                </div>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileVideo")}</div>
                    <div className={styles.tileValue} title={videoSummary}>
                        {videoSummary}
                    </div>
                </div>
                <div className={styles.tile}>
                    <div className={styles.tileLabel}>{t("tileCodec")}</div>
                    <div className={styles.tileValue}>{codecSummary}</div>
                </div>
            </div>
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
                <SwitchRow
                    title={t("blockTouch")}
                    checked={settings.disable_touch === true}
                    onChange={onToggleDisableTouch}
                    styles={styles}
                />
            </section>
        </>
    );
}
