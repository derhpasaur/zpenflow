import { Button, Dropdown, Option, mergeClasses } from "@fluentui/react-components";
import { invoke } from "@tauri-apps/api/core";
import pkg from "../../package.json";
import { Row, SwitchRow } from "../components/Controls.jsx";
import {
    AUTO_GPU_SENTINEL,
    normalizeGpuName,
    findGpuByName,
    formatGpuChoice,
    resolveSelectedGpuLabel,
} from "../lib/helpers.js";

export function SystemPage({ ctx }) {
    const { t, styles, settings, gpuAdapters = [], updateSystemSetting, elevated } = ctx;
    const languages = [
        ["system", t("languageSystem")],
        ["en", "English"],
        ["zh", "简体中文"],
    ];
    const themes = [
        ["system", t("themeSystem")],
        ["light", t("themeLight")],
        ["dark", t("themeDark")],
    ];
    const language = settings.language ?? "system";
    const theme = settings.theme ?? "system";

    // Deduplicate by adapter name (MttVDD matches by friendlyname string).
    const uniqueGpus = [];
    const seenGpuNames = new Set();
    for (const g of gpuAdapters) {
        if (!g?.name || seenGpuNames.has(g.name)) continue;
        seenGpuNames.add(g.name);
        uniqueGpus.push(g);
    }

    const savedGpu = normalizeGpuName(settings.vdd_gpu);
    const matchedGpu = findGpuByName(savedGpu, uniqueGpus);
    const selectedGpuValue = matchedGpu ? matchedGpu.name : (savedGpu ?? AUTO_GPU_SENTINEL);
    const selectedGpuLabel = resolveSelectedGpuLabel(savedGpu, uniqueGpus, t);
    const gpuIsMissing = Boolean(savedGpu && !matchedGpu);

    return (
        <>
            <section className={styles.card}>
                <SwitchRow
                    title={t("autostart")}
                    checked={settings.autostart}
                    onChange={(v) => updateSystemSetting("autostart", v)}
                    styles={styles}
                />
                <SwitchRow
                    title={t("runAsAdmin")}
                    desc={t("runAsAdminDesc", { now: elevated ? t("elevatedNow") : t("unelevatedNow") })}
                    checked={settings.run_as_admin}
                    onChange={(v) => updateSystemSetting("run_as_admin", v)}
                    styles={styles}
                />
                <SwitchRow
                    title={t("hud")}
                    desc={t("hudDesc")}
                    checked={settings.hud_enabled !== false}
                    onChange={(v) => updateSystemSetting("hud_enabled", v)}
                    styles={styles}
                />
                <Row title={t("vddGpu")} desc={t("vddGpuDesc")} styles={styles}>
                    <Dropdown
                        aria-label={t("vddGpu")}
                        className={styles.gpuDropdown}
                        value={selectedGpuLabel}
                        selectedOptions={[selectedGpuValue]}
                        onOptionSelect={(_, d) => {
                            const next = d.optionValue === AUTO_GPU_SENTINEL ? null : d.optionValue;
                            if (next === savedGpu) return;
                            updateSystemSetting("vdd_gpu", next);
                        }}
                    >
                        <Option value={AUTO_GPU_SENTINEL}>{t("vddGpuAuto")}</Option>
                        {uniqueGpus.map((g) => (
                            <Option key={g.name} value={g.name}>
                                {formatGpuChoice(g, t)}
                            </Option>
                        ))}
                        {gpuIsMissing && (
                            <Option key={`missing:${savedGpu}`} value={savedGpu}>
                                {t("gpuDisconnected", { name: savedGpu })}
                            </Option>
                        )}
                    </Dropdown>
                </Row>
                <Row title={t("language")} styles={styles}>
                    <Dropdown
                        aria-label={t("language")}
                        className={styles.dropdown}
                        value={(languages.find(([k]) => k === language) ?? languages[0])[1]}
                        selectedOptions={[language]}
                        onOptionSelect={(_, d) => updateSystemSetting("language", d.optionValue)}
                    >
                        {languages.map(([k, l]) => (
                            <Option key={k} value={k}>
                                {l}
                            </Option>
                        ))}
                    </Dropdown>
                </Row>
                <Row title={t("theme")} styles={styles}>
                    <Dropdown
                        aria-label={t("theme")}
                        className={styles.dropdown}
                        value={(themes.find(([k]) => k === theme) ?? themes[0])[1]}
                        selectedOptions={[theme]}
                        onOptionSelect={(_, d) => updateSystemSetting("theme", d.optionValue)}
                    >
                        {themes.map(([k, l]) => (
                            <Option key={k} value={k}>
                                {l}
                            </Option>
                        ))}
                    </Dropdown>
                </Row>
            </section>
            <section className={mergeClasses(styles.card, styles.about)}>
                <div className={styles.flexGrow}>
                    <div>Penflow {pkg.version}</div>
                    <div className={styles.rowDesc}>{t("aboutDesc")}</div>
                </div>
                <Button onClick={() => invoke("open_log_folder").catch(() => {})}>{t("openLogs")}</Button>
            </section>
        </>
    );
}
