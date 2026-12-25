import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../../../store";
import { ensureDeepFilterInstalled } from "../../elements/DeepFilterDownloadDialog";
import { saveAudioSettings } from "../../../preferencesStorage";
import {
  AUDIO_SETTINGS_CHANGED_EVENT,
  notifyAudioSettingsChanged,
} from "../../../utils/audioActivation";
import type {
  AudioDevice,
  AudioSettings,
  NoiseSuppressionAlgorithm,
} from "../../../types";
import { CloseIcon, MicIcon, PlayIcon } from "../../../icons";
import styles from "./VoiceDockEnhancements.module.css";

type ReplayPhase =
  | { phase: "idle" }
  | { phase: "recording"; elapsed_ms: number; capacity_ms: number }
  | { phase: "playing"; elapsed_ms: number; total_ms: number };

const DENOISE_OPTIONS: readonly {
  id: NoiseSuppressionAlgorithm;
  label: string;
}[] = [
  { id: "rnnoise", label: "RNNoise" },
  { id: "deepfilternet", label: "DFN3" },
  { id: "none", label: "关闭" },
];

/** Live ping latency badge driven by backend `ping-latency` events. */
export function VoicePingBadge({
  compact = false,
  onClick,
}: Readonly<{
  compact?: boolean;
  onClick?: () => void;
}>) {
  const status = useAppStore((s) => s.status);
  const [rttMs, setRttMs] = useState<number | null>(null);

  useEffect(() => {
    if (status !== "connected") {
      setRttMs(null);
      return;
    }
    const unlistenPromise = listen<{ rtt_ms: number }>("ping-latency", (ev) => {
      setRttMs(ev.payload.rtt_ms);
    });
    return () => {
      unlistenPromise.then((u) => u());
    };
  }, [status]);

  if (status !== "connected") return null;

  const rounded = rttMs !== null ? Math.round(rttMs) : null;
  const tierClass =
    rounded === null
      ? styles.pingIdle
      : rounded < 60
        ? styles.pingGreat
        : rounded <= 140
          ? styles.pingWarn
          : styles.pingPoor;

  const pingDisplay = rounded !== null ? `${rounded}ms` : "--ms";

  return (
    <button
      type="button"
      className={`${styles.pingBadge} ${tierClass} ${compact ? styles.pingCompact : ""}`}
      onClick={onClick}
      title={
        rounded !== null
          ? `当前网络延迟 ${rounded} ms（点击打开语音诊断）`
          : "已连接（等待测速心跳…点击打开语音诊断）"
      }
      aria-label={`网络延迟 ${pingDisplay}`}
    >
      <span className={styles.bars} aria-hidden="true">
        <span className={styles.bar1} />
        <span className={styles.bar2} />
        <span className={styles.bar3} />
      </span>
      <span className={styles.pingText}>
        {pingDisplay}
      </span>
    </button>
  );
}

interface VoiceQuickAudioPopoverProps {
  readonly onClose: () => void;
}

/** Quick upward popover above the bottom voice dock for mic/speaker/denoiser/mic-loopback. */
export function VoiceQuickAudioPopover({
  onClose,
}: VoiceQuickAudioPopoverProps) {
  const popoverRef = useRef<HTMLDivElement>(null);
  const [inputDevices, setInputDevices] = useState<AudioDevice[]>([]);
  const [outputDevices, setOutputDevices] = useState<AudioDevice[]>([]);
  const [settings, setSettings] = useState<AudioSettings | null>(null);
  const [replay, setReplay] = useState<ReplayPhase>({ phase: "idle" });
  const replayPhaseRef = useRef<ReplayPhase["phase"]>("idle");

  useEffect(() => {
    invoke<AudioDevice[]>("get_audio_devices")
      .then(setInputDevices)
      .catch(() => {});
    invoke<AudioDevice[]>("get_output_devices")
      .then(setOutputDevices)
      .catch(() => {});
    invoke<AudioSettings>("get_audio_settings")
      .then(setSettings)
      .catch(() => {});

    const onExternal = (e: Event) => {
      const next = (e as CustomEvent<AudioSettings>).detail;
      if (next) setSettings(next);
    };
    window.addEventListener(AUDIO_SETTINGS_CHANGED_EVENT, onExternal);
    return () => window.removeEventListener(AUDIO_SETTINGS_CHANGED_EVENT, onExternal);
  }, []);

  useEffect(() => {
    const unlistenPromise = listen<ReplayPhase>("voice-replay-state", (ev) => {
      replayPhaseRef.current = ev.payload.phase;
      setReplay(ev.payload);
    });
    return () => {
      unlistenPromise.then((u) => u());
      if (replayPhaseRef.current === "recording") {
        // Chain sequentially so recording -> playing -> idle never races.
        void invoke("stop_voice_replay")
          .then(() => invoke("stop_voice_replay"))
          .catch(() => {});
      } else if (replayPhaseRef.current === "playing") {
        void invoke("stop_voice_replay").catch(() => {});
      }
    };
  }, []);

  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (
        popoverRef.current &&
        target &&
        !popoverRef.current.contains(target) &&
        !target.closest("[data-quick-audio-trigger]")
      ) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [onClose]);

  const applyPatch = useCallback(
    async (patch: Partial<AudioSettings>) => {
      if (!settings) return;
      const next: AudioSettings = { ...settings, ...patch };
      setSettings(next);
      notifyAudioSettingsChanged(next);
      await saveAudioSettings(next).catch(() => {});
      await invoke("set_audio_settings", { settings: next }).catch(() => {});
    },
    [settings],
  );

  const toggleReplay = useCallback(async () => {
    if (replay.phase === "idle") {
      await invoke("start_voice_replay").catch(() => {});
    } else {
      await invoke("stop_voice_replay").catch(() => {});
    }
  }, [replay.phase]);

  return (
    <div
      ref={popoverRef}
      className={styles.popover}
      role="dialog"
      aria-label="快捷音频控制"
    >
      <div className={styles.popoverHeader}>
        <span className={styles.popoverTitle}>快捷音频调节</span>
        <button
          type="button"
          className={styles.closeBtn}
          onClick={onClose}
          aria-label="关闭"
        >
          <CloseIcon width={13} height={13} />
        </button>
      </div>

      <div className={styles.fieldGroup}>
        <label className={styles.fieldLabel} htmlFor="quick-input-device">
          麦克风设备
        </label>
        <select
          id="quick-input-device"
          className={styles.select}
          disabled={!settings}
          value={settings?.selected_device ?? ""}
          onChange={(e) =>
            void applyPatch({ selected_device: e.target.value || null })
          }
        >
          <option value="">跟随系统默认</option>
          {inputDevices.map((d) => (
            <option key={d.name} value={d.name}>
              {d.is_default ? `${d.name}（默认）` : d.name}
            </option>
          ))}
        </select>
      </div>

      <div className={styles.fieldGroup}>
        <label className={styles.fieldLabel} htmlFor="quick-output-device">
          扬声器 / 耳机
        </label>
        <select
          id="quick-output-device"
          className={styles.select}
          disabled={!settings}
          value={settings?.selected_output_device ?? ""}
          onChange={(e) =>
            void applyPatch({ selected_output_device: e.target.value || null })
          }
        >
          <option value="">跟随系统默认</option>
          {outputDevices.map((d) => (
            <option key={d.name} value={d.name}>
              {d.is_default ? `${d.name}（默认）` : d.name}
            </option>
          ))}
        </select>
      </div>

      <div className={styles.fieldGroup}>
        <span className={styles.fieldLabel}>AI 降噪模式</span>
        <div className={styles.segGroup}>
          {DENOISE_OPTIONS.map((opt) => {
            const active = settings?.denoiser_algorithm === opt.id;
            return (
              <button
                key={opt.id}
                type="button"
                className={`${styles.segBtn} ${active ? styles.segBtnActive : ""}`}
                aria-pressed={active}
                disabled={!settings}
                onClick={() => {
                  const apply = () =>
                    void applyPatch({
                      denoiser_algorithm: opt.id,
                      noise_suppression: opt.id !== "none",
                      denoiser_params: {},
                    });
                  if (opt.id === "deepfilternet") {
                    void ensureDeepFilterInstalled().then((ok) => {
                      if (ok) apply();
                    });
                    return;
                  }
                  apply();
                }}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      </div>

      <div className={styles.actionRow}>
        <button
          type="button"
          className={`${styles.loopbackBtn} ${
            replay.phase !== "idle" ? styles.loopbackActive : ""
          }`}
          onClick={() => void toggleReplay()}
        >
          {replay.phase === "idle" ? (
            <>
              <MicIcon width={13} height={13} />
              <span>一键回环试麦</span>
            </>
          ) : replay.phase === "recording" ? (
            <>
              <PlayIcon width={13} height={13} />
              <span>说话中 · 点此试听 ({(replay.elapsed_ms / 1000).toFixed(1)}s)</span>
            </>
          ) : (
            <>
              <PlayIcon width={13} height={13} />
              <span>正在播放试听 · 点此停止</span>
            </>
          )}
        </button>
      </div>
    </div>
  );
}
