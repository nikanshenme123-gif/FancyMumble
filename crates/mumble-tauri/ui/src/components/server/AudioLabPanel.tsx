import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ActivityIcon, CloseIcon, MicIcon, PlayIcon } from "../../icons";
import { useAppStore } from "../../store";
import { saveAudioSettings } from "../../preferencesStorage";
import { AUDIO_SETTINGS_CHANGED_EVENT } from "../../utils/audioActivation";
import { ensureDeepFilterInstalled } from "../elements/DeepFilterDownloadDialog";
import type { AudioSettings, CryptoStats, NoiseSuppressionAlgorithm } from "../../types";
import styles from "./AudioLabPanel.module.css";

interface AudioLabPanelProps {
  readonly onClose: () => void;
}

type ReplayPhase =
  | { phase: "idle" }
  | { phase: "recording"; elapsed_ms: number; capacity_ms: number }
  | { phase: "playing"; elapsed_ms: number; total_ms: number };

interface StudioPreset {
  readonly id: string;
  readonly title: string;
  readonly subtitle: string;
  readonly algorithm: NoiseSuppressionAlgorithm;
  readonly autoGain: boolean;
}

const STUDIO_PRESETS: readonly StudioPreset[] = [
  {
    id: "gaming",
    title: "游戏高负载",
    subtitle: "RNNoise 低占用",
    algorithm: "rnnoise",
    autoGain: true,
  },
  {
    id: "clarity",
    title: "清晰人声",
    subtitle: "DFN3 深度降噪",
    algorithm: "deepfilternet",
    autoGain: true,
  },
  {
    id: "raw",
    title: "纯净直通",
    subtitle: "无降噪零修饰",
    algorithm: "none",
    autoGain: false,
  },
];

function notifyAudioSettingsChanged(next: AudioSettings): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(AUDIO_SETTINGS_CHANGED_EVENT, { detail: next }));
  }
}

const MAX_RTT_POINTS = 30;

export default function AudioLabPanel({ onClose }: AudioLabPanelProps) {
  const udpActive = useAppStore((s) => s.udpActive);
  const voiceState = useAppStore((s) => s.voiceState);

  const [rtts, setRtts] = useState<number[]>([]);
  const [jitterMs, setJitterMs] = useState<number>(0);
  const [lossPct, setLossPct] = useState<number>(0);

  const [settings, setSettings] = useState<AudioSettings | null>(null);
  const [micTesting, setMicTesting] = useState(false);
  const micTestingRef = useRef(false);
  const [micAmp, setMicAmp] = useState<{ rms: number; peak: number }>({ rms: 0, peak: 0 });
  const [replay, setReplay] = useState<ReplayPhase>({ phase: "idle" });
  const replayPhaseRef = useRef<ReplayPhase["phase"]>("idle");
  const unmountedRef = useRef(false);
  const thresholdTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingSettingsRef = useRef<AudioSettings | null>(null);

  useEffect(() => {
    invoke<AudioSettings>("get_audio_settings")
      .then(setSettings)
      .catch(() => {});
    const onExternalChange = (e: Event) => {
      const next = (e as CustomEvent<AudioSettings>).detail;
      if (!next) return;
      setSettings((prev) => (prev === next ? prev : next));
    };
    window.addEventListener(AUDIO_SETTINGS_CHANGED_EVENT, onExternalChange);
    return () => window.removeEventListener(AUDIO_SETTINGS_CHANGED_EVENT, onExternalChange);
  }, []);

  useEffect(() => {
    invoke("start_latency_test").catch(() => {});
    return () => {
      invoke("stop_latency_test").catch(() => {});
    };
  }, []);

  useEffect(() => {
    let lastRtt: number | null = null;
    let ewmaJitter = 0;

    const unlistenPing = listen<{ rtt_ms: number }>("ping-latency", (ev) => {
      const rtt = ev.payload.rtt_ms;
      if (lastRtt !== null) {
        const diff = Math.abs(rtt - lastRtt);
        ewmaJitter += (diff - ewmaJitter) / 8;
        setJitterMs(ewmaJitter);
      }
      lastRtt = rtt;
      setRtts((prev) => [...prev.slice(-(MAX_RTT_POINTS - 1)), rtt]);
    });

    const unlistenStats = listen<CryptoStats>("crypto-stats", (ev) => {
      const good = ev.payload.from_client.good + ev.payload.to_client.good;
      const lost = ev.payload.from_client.lost + ev.payload.to_client.lost;
      const total = good + lost;
      setLossPct(total > 0 ? (lost / total) * 100 : 0);
    });

    return () => {
      unlistenPing.then((f) => f());
      unlistenStats.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (!micTesting) return;
    const unlisten = listen<{ rms: number; peak: number }>("mic-amplitude", (ev) => {
      setMicAmp(ev.payload);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, [micTesting]);

  const flushThresholdSave = useCallback(() => {
    if (thresholdTimerRef.current !== null) {
      clearTimeout(thresholdTimerRef.current);
      thresholdTimerRef.current = null;
    }
    const pending = pendingSettingsRef.current;
    if (!pending) return;
    pendingSettingsRef.current = null;
    notifyAudioSettingsChanged(pending);
    void saveAudioSettings(pending).catch(() => {});
    void invoke("set_audio_settings", { settings: pending }).catch(() => {});
  }, []);

  useEffect(() => {
    unmountedRef.current = false;
    const unlisten = listen<ReplayPhase>("voice-replay-state", (ev) => {
      replayPhaseRef.current = ev.payload.phase;
      setReplay(ev.payload);
    });
    return () => {
      unmountedRef.current = true;
      unlisten.then((f) => f());
      flushThresholdSave();
      if (micTestingRef.current) {
        void invoke("stop_mic_test").catch(() => {});
      }
      if (replayPhaseRef.current === "recording") {
        void invoke("stop_voice_replay").catch(() => {});
        void invoke("stop_voice_replay").catch(() => {});
      } else if (replayPhaseRef.current === "playing") {
        void invoke("stop_voice_replay").catch(() => {});
      }
    };
  }, [flushThresholdSave]);

  const applyPreset = useCallback(
    async (preset: StudioPreset) => {
      if (!settings) return;
      if (preset.algorithm === "deepfilternet") {
        const ok = await ensureDeepFilterInstalled();
        if (!ok) return;
      }
      if (thresholdTimerRef.current !== null) {
        clearTimeout(thresholdTimerRef.current);
        thresholdTimerRef.current = null;
      }
      pendingSettingsRef.current = null;
      const next: AudioSettings = {
        ...settings,
        denoiser_algorithm: preset.algorithm,
        auto_gain: preset.autoGain,
        denoiser_params: {},
      };
      setSettings(next);
      notifyAudioSettingsChanged(next);
      await saveAudioSettings(next).catch(() => {});
      await invoke("set_audio_settings", { settings: next }).catch(() => {});
    },
    [settings],
  );

  const handleThresholdChange = useCallback(
    (vadThreshold: number) => {
      if (!settings) return;
      const next: AudioSettings = {
        ...settings,
        vad_threshold: vadThreshold,
        auto_input_sensitivity: false,
      };
      setSettings(next);
      pendingSettingsRef.current = next;
      if (thresholdTimerRef.current !== null) {
        clearTimeout(thresholdTimerRef.current);
      }
      thresholdTimerRef.current = setTimeout(() => {
        thresholdTimerRef.current = null;
        const latest = pendingSettingsRef.current;
        if (!latest) return;
        pendingSettingsRef.current = null;
        notifyAudioSettingsChanged(latest);
        void saveAudioSettings(latest).catch(() => {});
        void invoke("set_audio_settings", { settings: latest }).catch(() => {});
      }, 120);
    },
    [settings],
  );

  const cancelReplayIfActive = useCallback(async () => {
    if (replayPhaseRef.current === "idle") return;
    const wasRecording = replayPhaseRef.current === "recording";
    await invoke("stop_voice_replay").catch(() => {});
    if (wasRecording) {
      await invoke("stop_voice_replay").catch(() => {});
    }
    replayPhaseRef.current = "idle";
    setReplay({ phase: "idle" });
  }, []);

  const toggleMicTest = useCallback(async () => {
    if (micTestingRef.current) {
      await invoke("stop_mic_test").catch(() => {});
      micTestingRef.current = false;
      setMicTesting(false);
      setMicAmp({ rms: 0, peak: 0 });
    } else {
      try {
        await cancelReplayIfActive();
        await invoke("start_mic_test");
        if (unmountedRef.current) {
          void invoke("stop_mic_test").catch(() => {});
          return;
        }
        micTestingRef.current = true;
        setMicTesting(true);
      } catch (e) {
        console.error("AudioLab mic test failed:", e);
      }
    }
  }, [cancelReplayIfActive]);

  const toggleReplay = useCallback(async () => {
    try {
      if (replayPhaseRef.current === "idle") {
        if (micTestingRef.current) {
          await invoke("stop_mic_test").catch(() => {});
          micTestingRef.current = false;
          setMicTesting(false);
          setMicAmp({ rms: 0, peak: 0 });
        }
        await invoke("start_voice_replay");
        if (unmountedRef.current) {
          void invoke("stop_voice_replay").catch(() => {});
          void invoke("stop_voice_replay").catch(() => {});
          return;
        }
        replayPhaseRef.current = "recording";
      } else {
        await invoke("stop_voice_replay");
      }
    } catch (e) {
      console.error("AudioLab voice replay failed:", e);
    }
  }, []);

  const latestRtt = rtts.length > 0 ? rtts[rtts.length - 1] : null;
  const sparkPoints = useMemo(() => buildSparklinePoints(rtts, 290, 40), [rtts]);
  const meterPct = Math.min(100, Math.sqrt(Math.max(0, micAmp.rms)) * 180);
  const gatePct = settings
    ? Math.min(100, Math.sqrt(Math.max(0, settings.vad_threshold)) * 180)
    : 18;

  const activePresetId = useMemo(() => {
    if (!settings) return null;
    if (settings.denoiser_algorithm === "rnnoise") return "gaming";
    if (settings.denoiser_algorithm === "deepfilternet") return "clarity";
    if (settings.denoiser_algorithm === "none") return "raw";
    return null;
  }, [settings]);

  const replayFillPct = (() => {
    if (replay.phase === "recording" && replay.capacity_ms > 0) {
      return Math.min(100, (replay.elapsed_ms / replay.capacity_ms) * 100);
    }
    if (replay.phase === "playing" && replay.total_ms > 0) {
      return Math.min(100, Math.max(0, ((replay.total_ms - replay.elapsed_ms) / replay.total_ms) * 100));
    }
    return 0;
  })();

  const replayLabel = (() => {
    switch (replay.phase) {
      case "idle":
        return "一键录制并回放自测（单人可用）";
      case "recording":
        return `正在录音 ${Math.round(replay.elapsed_ms / 1000)}s / ${Math.round(replay.capacity_ms / 1000)}s · 点击停止回放`;
      case "playing":
        return `正在回放处理后语音 ${Math.round(replay.elapsed_ms / 1000)}s / ${Math.round(replay.total_ms / 1000)}s`;
    }
  })();

  return (
    <aside className={styles.panel} aria-label="语音诊断实验室">
      <button
        type="button"
        className={styles.closeBtn}
        onClick={onClose}
        aria-label="关闭语音诊断"
        title="关闭语音诊断"
      >
        <CloseIcon width={15} height={15} />
      </button>

      <header className={styles.header}>
        <div className={styles.labBadgeIcon}>
          <ActivityIcon width={20} height={20} />
        </div>
        <div className={styles.headerText}>
          <h2 className={styles.title}>语音诊断实验室</h2>
          <p className={styles.subtitle}>实时链路监测与单人回放自测</p>
        </div>
      </header>

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>实时链路遥测</h3>
        <div className={styles.telemetryGrid}>
          <div className={styles.metricCard}>
            <span className={styles.metricLabel}>传输链路</span>
            <span
              data-testid="audiolab-transport"
              className={`${styles.metricValue} ${udpActive ? styles.metricGood : styles.metricWarn}`}
            >
              {udpActive ? "UDP 直连" : "TCP 隧道"}
            </span>
          </div>
          <div className={styles.metricCard}>
            <span className={styles.metricLabel}>实时延迟 (RTT)</span>
            <span className={styles.metricValue}>
              {latestRtt !== null ? `${latestRtt.toFixed(0)} ms` : "--"}
            </span>
          </div>
          <div className={styles.metricCard}>
            <span className={styles.metricLabel}>链路抖动</span>
            <span className={styles.metricValue}>
              {rtts.length > 1 ? `${jitterMs.toFixed(1)} ms` : "--"}
            </span>
          </div>
          <div className={styles.metricCard}>
            <span className={styles.metricLabel}>丢包率 / 语音</span>
            <span className={styles.metricValue}>
              {`${lossPct.toFixed(1)}% · ${voiceState === "active" ? "开麦" : voiceState === "muted" ? "闭麦" : "待机"}`}
            </span>
          </div>
        </div>
        {!udpActive && (
          <div className={styles.tcpNotice}>
            当前使用 TCP 隧道（已启用 TCP_NODELAY 与独立语音快车道，抗抖动缓存已就绪）。
          </div>
        )}
        <div
          className={styles.sparklineWrap}
          role="img"
          aria-label={
            rtts.length >= 2 && latestRtt !== null
              ? `延迟趋势图，当前 ${latestRtt.toFixed(0)} 毫秒，最低 ${Math.min(...rtts).toFixed(0)} 毫秒，最高 ${Math.max(...rtts).toFixed(0)} 毫秒`
              : "延迟趋势图，等待测速心跳采样"
          }
        >
          {sparkPoints ? (
            <>
              <svg className={styles.sparklineSvg} viewBox="0 0 290 40" preserveAspectRatio="none" aria-hidden="true">
                <polyline
                  fill="none"
                  stroke="var(--color-accent-bright)"
                  strokeWidth="1.75"
                  strokeLinejoin="round"
                  strokeLinecap="round"
                  points={sparkPoints}
                />
              </svg>
              <div className={styles.sparklineMeta} aria-hidden="true">
                <span>低 {Math.min(...rtts).toFixed(0)} ms</span>
                <span>高 {Math.max(...rtts).toFixed(0)} ms</span>
              </div>
            </>
          ) : (
            <div className={styles.sparklineEmpty}>
              <span className={styles.sparklineEmptyLine} aria-hidden="true" />
              <span className={styles.sparklineEmptyText}>等待延迟心跳采样…</span>
            </div>
          )}
        </div>
      </section>

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>场景一键预设</h3>
        <div className={styles.presetGrid}>
          {STUDIO_PRESETS.map((preset) => (
            <button
              key={preset.id}
              type="button"
              data-testid={`audiolab-preset-${preset.id}`}
              className={`${styles.presetBtn} ${activePresetId === preset.id ? styles.presetBtnActive : ""}`}
              aria-pressed={activePresetId === preset.id}
              onClick={() => void applyPreset(preset)}
              disabled={!settings}
            >
              <span className={styles.presetTitle}>{preset.title}</span>
              <span className={styles.presetSub}>{preset.subtitle}</span>
            </button>
          ))}
        </div>
      </section>

      <section className={styles.section}>
        <div className={styles.meterHeader}>
          <h3 className={styles.sectionTitle}>麦克风电平与噪声门</h3>
          <span className={styles.meterLegend}>
            {micTesting ? `实时 ${Math.round(meterPct)}%` : "竖线为门限"}
          </span>
        </div>
        <div className={styles.meterWrap}>
          <div className={styles.meterFill} style={{ width: `${meterPct}%` }} />
          <div className={styles.meterGateMarker} style={{ left: `${gatePct}%` }} />
        </div>
        {settings && (
          <div className={styles.sliderRow}>
            <span>门限</span>
            <input
              type="range"
              min={0.001}
              max={0.12}
              step={0.001}
              value={settings.vad_threshold}
              onChange={(e) => handleThresholdChange(Number(e.target.value))}
              className={styles.slider}
              aria-label="噪声门触发阈值"
            />
            <span className={styles.sliderValue}>{(settings.vad_threshold * 100).toFixed(1)}%</span>
          </div>
        )}
        <button
          type="button"
          data-testid="audiolab-mic-test"
          className={`${styles.actionBtn} ${micTesting ? styles.actionBtnActive : ""}`}
          aria-pressed={micTesting}
          onClick={() => void toggleMicTest()}
        >
          <MicIcon width={15} height={15} aria-hidden="true" />
          <span className={styles.actionBtnLabel}>
            {micTesting ? "停止实时麦克风监测" : "开始实时麦克风监测"}
          </span>
        </button>
      </section>

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>单人无陪测回放</h3>
        <button
          type="button"
          data-testid="audiolab-replay"
          className={`${styles.actionBtn} ${replay.phase !== "idle" ? styles.actionBtnActive : ""}`}
          onClick={() => void toggleReplay()}
        >
          {replay.phase !== "idle" && (
            <span className={styles.replayFill} style={{ width: `${replayFillPct}%` }} />
          )}
          <PlayIcon width={14} height={14} />
          <span className={styles.actionBtnLabel}>{replayLabel}</span>
        </button>
        <p className={styles.hintText}>
          声音将完整经过当前降噪、AGC 自动增益与噪声门处理后回放，不用等朋友上线即可验证音质与不卡顿。
        </p>
      </section>
    </aside>
  );
}

function buildSparklinePoints(values: readonly number[], width: number, height: number): string {
  if (values.length < 2) return "";
  const min = Math.min(...values);
  const max = Math.max(...values, min + 10);
  const pad = 4;
  return values
    .map((v, idx) => {
      const x = (idx / (values.length - 1)) * (width - pad * 2) + pad;
      const y = height - pad - ((v - min) / (max - min)) * (height - pad * 2);
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
}
