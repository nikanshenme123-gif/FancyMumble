import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useTranslation } from "react-i18next";
import { ensureDeepFilterInstalled } from "../../components/elements/DeepFilterDownloadDialog";
import type {
  AudioDevice,
  AudioSettings,
  CryptoStats,
  NoiseSuppressionAlgorithm,
  PacketStats,
  UserEntry,
  UserPreferences,
  VoiceOverlayDockEdge,
  VoiceOverlayLayout,
  VoiceOverlayPosition,
  VoiceOverlayShowMode,
} from "../../types";
import { getPreferences, updatePreferences } from "../../preferencesStorage";
import {
  ActivityIcon,
  AudioWaveformIcon,
  MicOffIcon,
  SlidersIcon,
  SparklesIcon,
} from "../../icons";
import { isDesktopPlatform } from "../../utils/platform";
import { useAppStore } from "../../store";
import { getUserVolumeKey, getUserVolumeCandidateKeys, resolveActiveServerKey } from "../../utils/userVolume";
import { Toggle, SliderField } from "./SharedControls";
import { DenoiserAdvancedControls } from "./DenoiserAdvancedControls";
import { ActivationModeSelector } from "./ActivationModeSelector";
import { CalibrationPanel } from "./CalibrationPanel";
import { RadioCardGroup, type RadioCardOption } from "../../components/elements/RadioCardGroup";
import styles from "./SettingsPage.module.css";
import panelStyles from "./AudioPanel.module.css";
import { registerSettings } from "./settingsSearchRegistry";

registerSettings("voice")
  .add("audio.inputDevice", ["microphone", "mic"])
  .add("audio.outputDevice", ["speaker", "headphones"])
  .add("audio.activationMode", ["voice activity", "vad", "push to talk", "ptt"])
  .add("audio.noiseSuppression", ["denoise", "background noise"])
  .add("audio.audioProcessing", ["echo", "gain"])
  .add("audio.compression")
  .add("audio.network", ["jitter", "bandwidth"])
  .add("audio.stats.title", ["statistics", "debug"])
  .add("audio.expert");

const FRAME_SIZE_OPTIONS = [
  { value: 10, label: "10 ms" },
  { value: 20, label: "20 ms" },
  { value: 40, label: "40 ms" },
  { value: 60, label: "60 ms" },
];

function buildDenoiserOptions(t: (key: string) => string): readonly RadioCardOption<NoiseSuppressionAlgorithm>[] {
  return [
    {
      value: "none",
      label: t("audio.denoiser.off"),
      description: t("audio.denoiser.offDesc"),
      Icon: MicOffIcon,
    },
    {
      value: "rnnoise",
      label: t("audio.denoiser.rnnoise"),
      description: t("audio.denoiser.rnnoiseDesc"),
      Icon: ActivityIcon,
    },
    {
      value: "deepfilternet",
      label: t("audio.denoiser.deepfilternet"),
      description: t("audio.denoiser.deepfilternetDesc"),
      Icon: SparklesIcon,
    },
    {
      value: "omlsa_imcra",
      label: t("audio.denoiser.omlsa"),
      description: t("audio.denoiser.omlsaDesc"),
      Icon: SlidersIcon,
    },
    {
      value: "spectral_subtraction",
      label: t("audio.denoiser.spectral"),
      description: t("audio.denoiser.spectralDesc"),
      Icon: AudioWaveformIcon,
    },
  ];
}

function StatsRow({ label, stats }: Readonly<{ label: string; stats: PacketStats }>) {
  const total = stats.good + stats.late + stats.lost;
  const lossPercent = total > 0 ? ((stats.lost / total) * 100).toFixed(1) : "0.0";
  return (
    <div className={panelStyles.statsRow}>
      <span className={panelStyles.statsLabel}>{label}</span>
      <span className={panelStyles.statsValues}>
        {stats.good} good &middot; {stats.late} late &middot; {stats.lost} lost ({lossPercent}%) &middot; {stats.resync} resync
      </span>
    </div>
  );
}

function AudioStatsSection() {
  const { t } = useTranslation("settings");
  const [cryptoStats, setCryptoStats] = useState<CryptoStats | null>(null);

  useEffect(() => {
    const unlisten = listen<CryptoStats>("crypto-stats", (event) => {
      setCryptoStats(event.payload);
    });
    return () => { unlisten.then((f) => f()); };
  }, []);

  if (!cryptoStats) {
    return (
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("audio.stats.title")}</h3>
        <p className={styles.fieldHint}>
          {t("audio.stats.noStats")}
        </p>
      </section>
    );
  }

  return (
    <section className={styles.section}>
      <h3 className={styles.sectionTitle}>{t("audio.stats.title")}</h3>
      <p className={styles.fieldHint}>
        {t("audio.stats.udpCounters")}
      </p>
      <StatsRow label={t("audio.stats.toClient")} stats={cryptoStats.to_client} />
      <StatsRow label={t("audio.stats.fromClient")} stats={cryptoStats.from_client} />
    </section>
  );
}

function formatVolumeIdentity(
  key: string,
  users: ReadonlyArray<UserEntry>,
  serverKey?: string,
): { display: string; sessions: number[] } {
  const matchingSessions: number[] = [];
  let onlineName: string | null = null;
  for (const u of users) {
    if (
      getUserVolumeKey(u, serverKey) === key ||
      u.hash === key ||
      getUserVolumeCandidateKeys(u, serverKey).includes(key)
    ) {
      matchingSessions.push(u.session);
      if (!onlineName) onlineName = u.name;
    }
  }
  if (onlineName) {
    return { display: onlineName, sessions: matchingSessions };
  }
  if (key.startsWith("name:")) {
    const parts = key.split(":");
    return { display: parts[parts.length - 1] || key, sessions: matchingSessions };
  }
  if (key.startsWith("uid:")) {
    const parts = key.split(":");
    return { display: `User #${parts[parts.length - 1] || key}`, sessions: matchingSessions };
  }
  return {
    display: key.length > 16 ? `${key.slice(0, 8)}...${key.slice(-6)}` : key,
    sessions: matchingSessions,
  };
}

function VoiceOverlaySettingsSection() {
  const { t } = useTranslation("settings");
  const [enabled, setEnabled] = useState(false);
  const [position, setPosition] = useState<VoiceOverlayPosition>("left-center");
  const [onlySpeaking, setOnlySpeaking] = useState(false);
  const [opacity, setOpacity] = useState(0.45);
  const [locked, setLocked] = useState(true);
  const [showMode, setShowMode] = useState<VoiceOverlayShowMode>("auto");

  useEffect(() => {
    getPreferences()
      .then((prefs) => {
        setEnabled(prefs.voiceOverlayEnabled ?? false);
        setPosition(prefs.voiceOverlayPosition ?? "left-center");
        setOnlySpeaking(prefs.voiceOverlayOnlySpeaking ?? false);
        setOpacity(prefs.voiceOverlayOpacity ?? 0.45);
        setLocked(prefs.voiceOverlayLocked ?? true);
        setShowMode(prefs.voiceOverlayShowMode ?? "auto");
      })
      .catch(() => {});

    const handler = (e: Event) => {
      const detail = (e as CustomEvent<Partial<UserPreferences>>).detail;
      if (!detail) return;
      if (detail.voiceOverlayEnabled !== undefined) setEnabled(detail.voiceOverlayEnabled);
      if (detail.voiceOverlayPosition !== undefined) setPosition(detail.voiceOverlayPosition);
      if (detail.voiceOverlayOnlySpeaking !== undefined) setOnlySpeaking(detail.voiceOverlayOnlySpeaking);
      if (detail.voiceOverlayOpacity !== undefined) setOpacity(detail.voiceOverlayOpacity);
      if (detail.voiceOverlayLocked !== undefined) setLocked(detail.voiceOverlayLocked);
      if (detail.voiceOverlayShowMode !== undefined) setShowMode(detail.voiceOverlayShowMode);
    };
    window.addEventListener("preferences-changed", handler);
    return () => window.removeEventListener("preferences-changed", handler);
  }, []);

  return (
    <section className={styles.section}>
      <h3 className={styles.sectionTitle}>
        {t("audio.overlay.title", { defaultValue: "游戏内语音悬浮窗" })}
      </h3>
      <p className={styles.fieldHint}>
        {t("audio.overlay.hint", {
          defaultValue: "在桌面上层置顶显示当前说话的队友（鼠标点击穿透，不影响游戏操作，适配窗口化/无边框游戏）。",
        })}
      </p>

      <div className={styles.toggleRow}>
        <div className={styles.toggleInfo}>
          <span className={styles.fieldLabel}>
            {t("audio.overlay.enable", { defaultValue: "开启语音悬浮窗" })}
          </span>
        </div>
        <Toggle
          checked={enabled}
          onChange={() => {
            const next = !enabled;
            setEnabled(next);
            void updatePreferences({ voiceOverlayEnabled: next });
          }}
        />
      </div>

      {enabled && (
        <>
          <div className={styles.field}>
            <span className={styles.fieldLabel}>
              {t("audio.overlay.showMode", { defaultValue: "显示时机" })}
            </span>
            <select
              className={styles.select}
              value={showMode}
              onChange={(e) => {
                const next = e.target.value as VoiceOverlayShowMode;
                setShowMode(next);
                void updatePreferences({ voiceOverlayShowMode: next });
              }}
            >
              <option value="auto">
                {t("audio.overlay.showModeAuto", { defaultValue: "后台 / 托盘 / 被覆盖时自动显示（推荐）" })}
              </option>
              <option value="always">
                {t("audio.overlay.showModeAlways", { defaultValue: "始终显示（主窗口在前台也显示）" })}
              </option>
            </select>
          </div>

          <div className={styles.field}>
            <span className={styles.fieldLabel}>
              {t("audio.overlay.position", { defaultValue: "显示位置" })}
            </span>
            <select
              className={styles.select}
              value={position}
              onChange={(e) => {
                const next = e.target.value as VoiceOverlayPosition;
                const dockEdge: VoiceOverlayDockEdge =
                  next === "top-right" || next === "bottom-right" ? "right" : "left";
                const layout: VoiceOverlayLayout = "vertical";
                setPosition(next);
                void updatePreferences({
                  voiceOverlayPosition: next,
                  voiceOverlayCustomX: null,
                  voiceOverlayCustomY: null,
                  voiceOverlayLayout: layout,
                  voiceOverlayDockEdge: dockEdge,
                });
              }}
            >
              <option value="left-center">{t("audio.overlay.posLeftCenter", { defaultValue: "左侧居中（推荐）" })}</option>
              <option value="top-left">{t("audio.overlay.posTopLeft", { defaultValue: "左上角" })}</option>
              <option value="top-right">{t("audio.overlay.posTopRight", { defaultValue: "右上角" })}</option>
              <option value="bottom-left">{t("audio.overlay.posBottomLeft", { defaultValue: "左下角" })}</option>
              <option value="bottom-right">{t("audio.overlay.posBottomRight", { defaultValue: "右下角" })}</option>
            </select>
          </div>

          <div className={styles.field}>
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
              <button
                type="button"
                className={styles.ghostBtn}
                onClick={() => {
                  const next = !locked;
                  setLocked(next);
                  void updatePreferences({ voiceOverlayLocked: next });
                }}
              >
                {locked
                  ? t("audio.overlay.unlockDrag", { defaultValue: "解锁自由拖动位置" })
                  : t("audio.overlay.lockOverlay", { defaultValue: "锁定位置并恢复鼠标穿透" })}
              </button>
              <button
                type="button"
                className={styles.ghostBtn}
                onClick={() => {
                  setPosition("left-center");
                  void updatePreferences({
                    voiceOverlayPosition: "left-center",
                    voiceOverlayCustomX: null,
                    voiceOverlayCustomY: null,
                    voiceOverlayLayout: "vertical",
                    voiceOverlayDockEdge: "left",
                  });
                }}
              >
                {t("audio.overlay.resetPos", { defaultValue: "恢复默认左侧位置" })}
              </button>
            </div>
            <p className={styles.fieldHint}>
              {locked
                ? t("audio.overlay.lockedHint", {
                    defaultValue: "当前已锁定：游戏内点击会穿透悬浮窗。点「解锁自由拖动位置」即可随意拖拽摆放。",
                  })
                : t("audio.overlay.unlockedHint", {
                    defaultValue: "当前已解锁：直接在悬浮窗上按住鼠标即可拖到任意位置，放好后点击「锁定穿透」。",
                  })}
            </p>
          </div>

          <div className={styles.toggleRow}>
            <div className={styles.toggleInfo}>
              <span className={styles.fieldLabel}>
                {t("audio.overlay.onlySpeaking", { defaultValue: "仅显示正在说话的成员" })}
              </span>
              <p className={styles.fieldHint}>
                {t("audio.overlay.onlySpeakingHint", {
                  defaultValue: "开启后平时隐藏无人说话的列表，只有队友开麦说话或自己静音时才显示提示条。",
                })}
              </p>
            </div>
            <Toggle
              checked={onlySpeaking}
              onChange={() => {
                const next = !onlySpeaking;
                setOnlySpeaking(next);
                void updatePreferences({ voiceOverlayOnlySpeaking: next });
              }}
            />
          </div>

          <SliderField
            label={t("audio.overlay.opacity", { defaultValue: "背景不透明度" })}
            min={0.2}
            max={0.9}
            step={0.05}
            value={opacity}
            onChange={(v) => {
              setOpacity(v);
              void updatePreferences({ voiceOverlayOpacity: v });
            }}
            format={(v) => `${Math.round(v * 100)}%`}
          />
        </>
      )}
    </section>
  );
}

function SavedUserVolumesSection() {
  const { t } = useTranslation("settings");
  const userVolumes = useAppStore((s) => s.userVolumes);
  const users = useAppStore((s) => s.users);
  const activeServerId = useAppStore((s) => s.activeServerId);
  const sessions = useAppStore((s) => s.sessions);
  const pendingConnect = useAppStore((s) => s.pendingConnect);
  const setUserVolume = useAppStore((s) => s.setUserVolume);

  const entries = Object.entries(userVolumes);
  if (entries.length === 0) return null;

  const serverKey = resolveActiveServerKey({ activeServerId, sessions, pendingConnect });

  const resetOne = (key: string, matchingSessions: number[]) => {
    setUserVolume(key, 100);
    for (const session of matchingSessions) {
      invoke("set_user_volume", { session, volume: 1 }).catch(() => undefined);
    }
  };

  const resetAll = () => {
    for (const [key] of entries) {
      const info = formatVolumeIdentity(key, users, serverKey);
      resetOne(key, info.sessions);
    }
  };

  return (
    <section className={styles.section}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
        <h3 className={styles.sectionTitle} style={{ margin: 0 }}>
          {t("audio.savedUserVolumes", { defaultValue: "Saved per-user volumes" })}
        </h3>
        <button type="button" className={styles.ghostBtn} onClick={resetAll}>
          {t("audio.resetAllVolumes", { defaultValue: "Reset all" })}
        </button>
      </div>
      <p className={styles.fieldHint}>
        {t("audio.savedUserVolumesHint", {
          defaultValue:
            "Per-user volume adjustments are remembered automatically by TLS certificate identity and reapplied whenever you share a server.",
        })}
      </p>
      <div className={styles.savedVolumeList}>
        {entries.map(([key, pct]) => {
          const info = formatVolumeIdentity(key, users, serverKey);
          return (
            <div key={key} className={styles.savedVolumeRow}>
              <div className={styles.savedVolumeMeta}>
                <span className={styles.savedVolumeName} title={key}>
                  {info.display}
                </span>
                <span className={styles.savedVolumePct}>{pct}%</span>
              </div>
              <button
                type="button"
                className={styles.ghostBtn}
                onClick={() => resetOne(key, info.sessions)}
              >
                {t("audio.resetVolume", { defaultValue: "Reset" })}
              </button>
            </div>
          );
        })}
      </div>
    </section>
  );
}

export function AudioPanel({
  devices,
  outputDevices,
  settings,
  onChange,
  isExpert,
  useRodioBackend,
  onToggleAudioBackend,
}: Readonly<{
  devices: AudioDevice[];
  outputDevices: AudioDevice[];
  settings: AudioSettings;
  onChange: (patch: Partial<AudioSettings>) => void;
  isExpert: boolean;
  useRodioBackend: boolean;
  onToggleAudioBackend: () => void;
}>) {
  const { t } = useTranslation("settings");
  const tStr = t as (key: string) => string;
  const denoiserOptions = buildDenoiserOptions(tStr);
  const [availableAlgorithms, setAvailableAlgorithms] = useState<
    NoiseSuppressionAlgorithm[]
  >(["none", "rnnoise", "deepfilternet", "omlsa_imcra", "spectral_subtraction"]);
  const [dfMissing, setDfMissing] = useState(false);
  useEffect(() => {
    invoke<NoiseSuppressionAlgorithm[]>("get_available_denoiser_algorithms")
      .then((algos) => {
        if (Array.isArray(algos)) setAvailableAlgorithms(algos);
      })
      .catch(() => { /* keep the conservative default */ });
  }, []);
  useEffect(() => {
    if (settings.denoiser_algorithm !== "deepfilternet") {
      setDfMissing(false);
      return;
    }
    invoke<{ installed?: boolean }>("deepfilter_plugin_status", { checkRemote: false })
      .then((s) => setDfMissing(s?.installed === false))
      .catch(() => setDfMissing(false));
  }, [settings.denoiser_algorithm]);

  const isVoiceGate = !settings.push_to_talk && settings.noise_suppression;

  return (
    <>
      <h2 className={styles.panelTitle}>{t("audio.panelTitle")}</h2>

      {/* -- Input & Output Devices (side by side) ---------- */}
      <section className={styles.section}>
        <div className={panelStyles.deviceColumns}>
          <div className={panelStyles.deviceColumn}>
            <h3 className={styles.sectionTitle}>{t("audio.inputDevice")}</h3>
            <select
              className={styles.select}
              value={settings.selected_device ?? ""}
              onChange={(e) =>
                onChange({
                  selected_device: e.target.value === "" ? null : e.target.value,
                })
              }
            >
              <option value="">{t("audio.systemDefault")}</option>
              {devices.map((d, i) => (
                <option key={`in-${i}-${d.name}`} value={d.name}>
                  {d.name}
                  {d.is_default ? ` ${t("audio.deviceDefault")}` : ""}
                </option>
              ))}
            </select>
            <SliderField
              label={t("audio.microphoneVolume")}
              min={0}
              max={2}
              step={0.01}
              value={settings.input_volume}
              onChange={(v) => onChange({ input_volume: v })}
              format={(v) => `${Math.round(v * 100)}%`}
            />
          </div>

          <div className={panelStyles.deviceColumn}>
            <h3 className={styles.sectionTitle}>{t("audio.outputDevice")}</h3>
            <select
              className={styles.select}
              value={settings.selected_output_device ?? ""}
              onChange={(e) =>
                onChange({
                  selected_output_device:
                    e.target.value === "" ? null : e.target.value,
                })
              }
            >
              <option value="">{t("audio.systemDefault")}</option>
              {outputDevices.map((d, i) => (
                <option key={`out-${i}-${d.name}`} value={d.name}>
                  {d.name}
                  {d.is_default ? ` ${t("audio.deviceDefault")}` : ""}
                </option>
              ))}
            </select>
            <SliderField
              label={t("audio.speakerVolume")}
              min={0}
              max={2}
              step={0.01}
              value={settings.output_volume}
              onChange={(v) => onChange({ output_volume: v })}
              format={(v) => `${Math.round(v * 100)}%`}
            />
          </div>
        </div>
      </section>

      {/* -- Activation Mode + Voice Gate ---------------------------- */}
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("audio.activationMode")}</h3>
        <p className={styles.fieldHint}>
          {t("audio.activationModeHint")}
        </p>
        <ActivationModeSelector settings={settings} onChange={onChange} />
        {settings.push_to_talk && (
          <p
            className={styles.fieldHint}
            dangerouslySetInnerHTML={{ __html: t("audio.pttHint", { tab: t("audio.shortcutsTab") }) }}
          />
        )}
        {isVoiceGate && (
          <>
            <h4 className={styles.groupTitle}>{t("audio.voiceGate")}</h4>
            <CalibrationPanel settings={settings} onChange={onChange} />
          </>
        )}
      </section>

      {/* -- Noise Suppression --------------------------------------- */}
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("audio.noiseSuppression")}</h3>
        <p className={styles.fieldHint}>
          {t("audio.noiseSuppressionHint")}
        </p>
        <RadioCardGroup
          name="denoiser_algorithm"
          options={denoiserOptions.filter((o) => availableAlgorithms.includes(o.value))}
          value={settings.denoiser_algorithm}
          onChange={(denoiser_algorithm) => {
            if (denoiser_algorithm === "deepfilternet") {
              void ensureDeepFilterInstalled().then((ok) => {
                if (ok) {
                  setDfMissing(false);
                  onChange({ denoiser_algorithm });
                }
              });
              return;
            }
            onChange({ denoiser_algorithm });
          }}
        />
        {dfMissing && (
          <p className={styles.fieldHint}>
            DeepFilterNet3 降噪插件尚未安装（当前已自动回退至 RNNoise）。{" "}
            <button
              type="button"
              className={styles.secondaryBtn}
              onClick={() => {
                void ensureDeepFilterInstalled().then((ok) => {
                  if (ok) {
                    setDfMissing(false);
                    onChange({ denoiser_algorithm: "deepfilternet" });
                  }
                });
              }}
            >
              立即下载
            </button>
          </p>
        )}
        {isExpert && (
          <DenoiserAdvancedControls
            algorithm={settings.denoiser_algorithm}
            settings={settings}
            onChange={onChange}
          />
        )}
      </section>

      {/* -- Audio Processing ------------------------------- */}
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("audio.audioProcessing")}</h3>

        <div className={styles.toggleRow}>
          <div className={styles.toggleInfo}>
            <span className={styles.fieldLabel}>
              {t("audio.echoCancellation", { defaultValue: "回声消除 (AEC)" })}
            </span>
            <p className={styles.fieldHint}>
              {t("audio.echoCancellationHint", {
                defaultValue: "使用外放/音箱时消除对方听到的回音（仅桌面端）",
              })}
            </p>
          </div>
          <label className={styles.switch}>
            <input
              type="checkbox"
              checked={settings.echo_cancellation ?? false}
              onChange={(e) => onChange({ echo_cancellation: e.target.checked })}
            />
            <span className={styles.slider} />
          </label>
        </div>

        <div className={styles.toggleRow}>
          <div className={styles.toggleInfo}>
            <span className={styles.fieldLabel}>{t("audio.autoGain")}</span>
            <p className={styles.fieldHint}>
              {t("audio.autoGainHint")}
            </p>
          </div>
          <Toggle
            checked={settings.auto_gain}
            onChange={() => onChange({ auto_gain: !settings.auto_gain })}
          />
        </div>

        {settings.auto_gain && !settings.auto_input_sensitivity && (
          <SliderField
            label={t("audio.maxAmplification")}
            hint={t("audio.maxAmplificationHint")}
            min={1}
            max={40}
            step={1}
            value={settings.max_gain_db}
            onChange={(v) => onChange({ max_gain_db: v })}
            format={(v) => `${Math.round(v)} dB`}
          />
        )}
      </section>

      {/* -- Compression ------------------------------------ */}
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("audio.compression")}</h3>
        <SliderField
          label={t("audio.quality")}
          hint={t("audio.qualityHint")}
          min={8}
          max={320}
          step={8}
          value={settings.bitrate_bps / 1000}
          onChange={(v) => onChange({ bitrate_bps: v * 1000 })}
          format={(v) => `${v} kb/s`}
        />
        <div className={styles.field}>
          <div className={styles.fieldRow}>
            <span className={styles.fieldLabel}>{t("audio.audioPerPacket")}</span>
            <span className={styles.sliderValue}>
              {settings.frame_size_ms} ms
            </span>
          </div>
          <p className={styles.fieldHint}>
            {t("audio.audioPerPacketHint")}
          </p>
          <div className={styles.radioGroup}>
            {FRAME_SIZE_OPTIONS.map((opt) => (
              <label key={opt.value} className={styles.radioLabel}>
                <input
                  type="radio"
                  name="frame_size_ms"
                  value={opt.value}
                  checked={settings.frame_size_ms === opt.value}
                  onChange={() => onChange({ frame_size_ms: opt.value })}
                />
                {opt.label}
              </label>
            ))}
          </div>
        </div>
      </section>

      {/* -- Network ---------------------------------------- */}
      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("audio.network")}</h3>

        <div className={styles.toggleRow}>
          <div className={styles.toggleInfo}>
            <span className={styles.fieldLabel}>{t("audio.forceTcpAudio")}</span>
            <p className={styles.fieldHint}>
              {t("audio.forceTcpAudioHint")}
            </p>
          </div>
          <Toggle
            checked={settings.force_tcp_audio}
            onChange={() => onChange({ force_tcp_audio: !settings.force_tcp_audio })}
          />
        </div>
      </section>

      {/* -- Expert settings -------------------------------- */}
      {isExpert && isDesktopPlatform() && (
        <section className={styles.section}>
          <h3 className={styles.sectionTitle}>{t("audio.expert")}</h3>
          <div className={styles.toggleRow}>
            <div className={styles.toggleInfo}>
              <span className={styles.fieldLabel}>{t("audio.legacyAudioBackend")}</span>
              <p className={styles.fieldHint}>
                {t("audio.legacyAudioBackendHint")}
              </p>
            </div>
            <Toggle
              checked={!useRodioBackend}
              onChange={onToggleAudioBackend}
            />
          </div>
        </section>
      )}

      {/* -- In-game Voice Overlay (desktop) --------------- */}
      {isDesktopPlatform() && <VoiceOverlaySettingsSection />}

      {/* -- Saved Per-User Volumes ------------------------- */}
      <SavedUserVolumesSection />

      {/* -- Audio Statistics -------------------------------- */}
      {isExpert && <AudioStatsSection />}


    </>
  );
}
