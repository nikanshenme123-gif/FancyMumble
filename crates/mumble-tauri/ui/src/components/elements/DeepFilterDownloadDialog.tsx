/**
 * On-demand DeepFilterNet3 plugin confirmation and download dialog.
 *
 * Triggered via `ensureDeepFilterInstalled()` whenever the user selects the
 * DeepFilterNet3 denoiser and the external plugin is not yet installed (or a
 * newer plugin version is available).
 */
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { formatBytes, formatSpeed, SpeedTracker } from "../../utils/downloadSpeed";
import styles from "./ConfirmDialog.module.css";

export interface DeepFilterPluginStatus {
  installed: boolean;
  loaded: boolean;
  installed_version: string | null;
  remote_version: string | null;
  update_available: boolean;
  download_size: number | null;
}

type DownloadProgressEvent =
  | { kind: "started"; total: number | null }
  | { kind: "chunk"; downloaded: number; total: number | null }
  | { kind: "finished" };

interface PromptRequest {
  status: DeepFilterPluginStatus;
  resolve: (proceed: boolean) => void;
}

const OPEN_EVENT = "open-deepfilter-download";

/**
 * Verify that the external DeepFilterNet3 plugin is installed (and up to date).
 * If missing or outdated, opens a confirmation dialog and only downloads after
 * the user clicks confirm. Returns `true` when it is safe to enable DeepFilterNet3.
 */
export async function ensureDeepFilterInstalled(): Promise<boolean> {
  let status: DeepFilterPluginStatus | undefined;
  try {
    status = await invoke<DeepFilterPluginStatus>("deepfilter_plugin_status", {
      checkRemote: true,
    });
  } catch {
    return true;
  }
  if (!status || typeof status.installed !== "boolean") return true;
  if (status.installed && !status.update_available) return true;

  return new Promise<boolean>((resolve) => {
    window.dispatchEvent(
      new CustomEvent<PromptRequest>(OPEN_EVENT, { detail: { status, resolve } }),
    );
  });
}

export default function DeepFilterDownloadDialog() {
  const [req, setReq] = useState<PromptRequest | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [downloaded, setDownloaded] = useState(0);
  const [total, setTotal] = useState<number | null>(null);
  const [speedBps, setSpeedBps] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const trackerRef = useRef(new SpeedTracker());

  useEffect(() => {
    const onOpen = (e: Event) => {
      const detail = (e as CustomEvent<PromptRequest>).detail;
      if (!detail) return;
      setReq(detail);
      setDownloading(false);
      setDownloaded(0);
      setTotal(detail.status.download_size);
      setSpeedBps(0);
      setError(null);
    };
    window.addEventListener(OPEN_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_EVENT, onOpen);
  }, []);

  useEffect(() => {
    if (!downloading) return;
    let cancelled = false;
    const unlistenPromise = listen<DownloadProgressEvent>("deepfilter://progress", (ev) => {
      if (cancelled) return;
      const p = ev.payload;
      if (p.kind === "started") {
        trackerRef.current.reset();
        setDownloaded(0);
        setTotal(p.total);
        setSpeedBps(0);
      } else if (p.kind === "chunk") {
        setDownloaded(p.downloaded);
        if (p.total != null) setTotal(p.total);
        setSpeedBps(trackerRef.current.sample(p.downloaded));
      } else if (p.kind === "finished") {
        setSpeedBps(0);
      }
    });
    return () => {
      cancelled = true;
      void unlistenPromise.then((u) => u());
    };
  }, [downloading]);

  if (!req) return null;

  const isUpdate = req.status.installed && req.status.update_available;
  const percent = total && total > 0 ? Math.min(100, Math.round((downloaded / total) * 100)) : null;

  const closeWith = (ok: boolean) => {
    const resolver = req.resolve;
    setReq(null);
    setDownloading(false);
    setError(null);
    resolver(ok);
  };

  const handleConfirm = async () => {
    setError(null);
    setDownloading(true);
    trackerRef.current.reset();
    try {
      await invoke<DeepFilterPluginStatus>("deepfilter_plugin_install");
      closeWith(true);
    } catch (err) {
      setDownloading(false);
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const sizeHint = req.status.download_size
    ? `（约 ${formatBytes(req.status.download_size)}）`
    : "";

  return (
    <div
      className={styles.overlay}
      onClick={() => { if (!downloading) closeWith(false); }}
    >
      <div
        className={styles.dialog}
        role="dialog"
        aria-modal="true"
        aria-label={isUpdate ? "更新 DeepFilterNet3 降噪插件" : "下载 DeepFilterNet3 降噪插件"}
        onClick={(e) => e.stopPropagation()}
      >
        <h3 className={styles.title}>
          {isUpdate ? "DeepFilterNet3 降噪插件有新版本" : "需要下载 DeepFilterNet3 降噪插件"}
        </h3>
        <p className={styles.body}>
          {isUpdate
            ? `检测到降噪插件更新（v${req.status.installed_version ?? "?"} → v${req.status.remote_version ?? "?"}）${sizeHint}，是否立即更新？`
            : `DeepFilterNet3 深度降噪插件尚未安装${sizeHint}。仅需下载一次，后续更新客户端不会重复下载，是否确定下载？`}
        </p>

        {downloading && (
          <div className={styles.progressWrap}>
            <div className={styles.progressBar}>
              <div
                className={styles.progressFill}
                style={{ width: percent != null ? `${percent}%` : "35%" }}
              />
            </div>
            <div className={styles.progressMeta}>
              <span>{percent != null ? `${percent}%` : "下载中..."}</span>
              <span>
                {speedBps > 0 ? `${formatSpeed(speedBps)} · ` : ""}
                {formatBytes(downloaded)}
                {total != null ? ` / ${formatBytes(total)}` : ""}
              </span>
            </div>
          </div>
        )}

        {error && <p className={styles.errorText}>{error}</p>}

        <div className={styles.actions}>
          <button
            type="button"
            className={styles.cancelBtn}
            onClick={() => closeWith(isUpdate)}
            disabled={downloading}
          >
            {isUpdate ? "继续使用旧版" : "取消"}
          </button>
          <button
            type="button"
            className={styles.confirmBtn}
            onClick={() => { void handleConfirm(); }}
            disabled={downloading}
          >
            {downloading ? "正在下载..." : isUpdate ? "确定更新" : "确定下载"}
          </button>
        </div>
      </div>
    </div>
  );
}
