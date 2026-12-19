/**
 * Branded auto-updater bootstrapper window.
 *
 * Rendered when the React entry point detects the `?updater=1` flag
 * (see [`isUpdaterWindow`]). Follows the active personalized theme
 * loaded by `main.tsx` and shares the same window chrome and design
 * tokens as the main desktop shell.
 */
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { marked } from "marked";
import { openUrl } from "@tauri-apps/plugin-opener";
import { WindowCloseIcon } from "../icons";
import BrandLogo from "../components/elements/BrandLogo";
import { sanitizeHtml } from "../utils/sanitizeHtml";
import { formatSpeed, SpeedTracker } from "../utils/downloadSpeed";
import { isForceUpdateRequired } from "./versionCheck";
import {
  isAutoInstall,
  isCheckingOnStartup,
  updaterApi,
  type ProgressEvent,
  type UpdateInfo,
} from "./api";
import styles from "./UpdaterWindow.module.css";

enum Phase {
  Checking = "checking",
  CheckError = "check_error",
  Idle = "idle",
  Downloading = "downloading",
  Installing = "installing",
  Done = "done",
  Error = "error",
}

export default function UpdaterWindow() {
  const autoInstall = useMemo(() => isAutoInstall(), []);
  const checkingOnStartup = useMemo(() => isCheckingOnStartup(), []);
  const [info, setInfo] = useState<UpdateInfo | null>(null);
  const [phase, setPhase] = useState<Phase>(() =>
    isCheckingOnStartup() ? Phase.Checking : Phase.Idle,
  );
  const [downloaded, setDownloaded] = useState(0);
  const [total, setTotal] = useState<number | null>(null);
  const [speedBps, setSpeedBps] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [checkTimedOut, setCheckTimedOut] = useState(false);
  const unlistenRef = useRef<(() => void) | null>(null);
  const autoStartedRef = useRef(false);
  const speedTrackerRef = useRef(new SpeedTracker());
  const [skipVersion, setSkipVersion] = useState(false);
  const { t } = useTranslation("common");

  const handleProgress = useCallback((event: ProgressEvent) => {
    if (event.kind === "started") {
      speedTrackerRef.current.reset();
      setPhase(Phase.Downloading);
      setTotal(event.total);
      setDownloaded(0);
      setSpeedBps(0);
    } else if (event.kind === "chunk") {
      setDownloaded(event.downloaded);
      if (event.total != null) setTotal(event.total);
      setSpeedBps(speedTrackerRef.current.sample(event.downloaded));
    } else if (event.kind === "finished") {
      setSpeedBps(0);
      setPhase(Phase.Installing);
    }
  }, []);

  const onInstall = useCallback(async () => {
    setError(null);
    setPhase(Phase.Downloading);
    try {
      await updaterApi.install();
      setPhase(Phase.Done);
      if (import.meta.env.DEV) {
        console.warn("[updater] dev mode: skipping relaunch, dismissing window");
        setTimeout(() => {
          updaterApi.dismiss().catch(() => updaterApi.closeWindow());
        }, 600);
        return;
      }
      try {
        await invoke("plugin:process|restart");
      } catch (err) {
        console.warn("relaunch failed", err);
      }
    } catch (err) {
      console.error(err);
      setError(err instanceof Error ? err.message : String(err));
      setPhase(Phase.Error);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    let unlistenCheckResult: (() => void) | null = null;
    let unlistenCheckError: (() => void) | null = null;

    if (checkingOnStartup) {
      void updaterApi
        .onCheckResult((u) => {
          if (cancelled) return;
          setError(null);
          setCheckTimedOut(false);
          setInfo(u);
          setPhase(Phase.Idle);
        })
        .then((un) => {
          if (cancelled) un();
          else unlistenCheckResult = un;
        });
      void updaterApi
        .onCheckError((err) => {
          if (cancelled) return;
          setCheckTimedOut(err.timed_out);
          setError(err.message);
          setPhase(Phase.CheckError);
        })
        .then((un) => {
          if (cancelled) un();
          else unlistenCheckError = un;
        });
      void updaterApi.pending().then((u) => {
        if (cancelled || !u) return;
        setError(null);
        setCheckTimedOut(false);
        setInfo(u);
        setPhase(Phase.Idle);
      });
      void updaterApi.checkError().then((err) => {
        if (cancelled || !err) return;
        setCheckTimedOut(err.timed_out);
        setError(err.message);
        setPhase(Phase.CheckError);
      });
    } else {
      void updaterApi.pending().then((u) => {
        if (cancelled) return;
        if (u) setInfo(u);
        else void updaterApi.check().then((fresh) => !cancelled && setInfo(fresh));
      });
    }

    void updaterApi.onProgress(handleProgress).then((un) => {
      if (cancelled) un();
      else unlistenRef.current = un;
    });
    return () => {
      cancelled = true;
      unlistenRef.current?.();
      unlistenCheckResult?.();
      unlistenCheckError?.();
    };
  }, [checkingOnStartup, handleProgress]);

  const onRetryCheck = useCallback(() => {
    setError(null);
    setCheckTimedOut(false);
    setPhase(Phase.Checking);
    void updaterApi.retryStartupCheck().catch((err) => {
      setCheckTimedOut(false);
      setError(err instanceof Error ? err.message : String(err));
      setPhase(Phase.CheckError);
    });
  }, []);

  // Auto-install: as soon as we know an update is pending,
  // start the download/install without waiting for a click.
  useEffect(() => {
    if (autoInstall && info && !autoStartedRef.current && phase === Phase.Idle) {
      autoStartedRef.current = true;
      void onInstall();
    }
  }, [autoInstall, info, phase, onInstall]);

  const forced = useMemo(
    () => (info ? isForceUpdateRequired(info.current_version, info.version) : false),
    [info],
  );

  const onLater = useCallback(() => {
    if (forced) return;
    const skipPromise = skipVersion && info
      ? updaterApi.setSkippedVersion(info.version)
      : Promise.resolve();
    void skipPromise.finally(() => {
      updaterApi.dismiss().catch(() => updaterApi.closeWindow());
    });
  }, [forced, skipVersion, info]);

  const notesHtml = useMemo(() => {
    if (!info?.body) return "";
    const raw = marked.parse(info.body, { async: false, gfm: true, breaks: true });
    return sanitizeHtml(typeof raw === "string" ? raw : "");
  }, [info?.body]);

  const onNotesClick = useCallback((e: MouseEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement | null;
    const anchor = target?.closest("a");
    if (!anchor) return;
    e.preventDefault();
    const href = anchor.getAttribute("href") ?? "";
    if (/^https?:\/\//i.test(href)) {
      void openUrl(href).catch(() => undefined);
    }
  }, []);

  const percent = useMemo(() => {
    if (!total || total <= 0) return null;
    return Math.min(100, Math.round((downloaded / total) * 100));
  }, [downloaded, total]);

  const busy = phase === Phase.Downloading || phase === Phase.Installing;
  const heading = useMemo((): string => {
    switch (phase) {
      case Phase.Checking:
        return t("updater.heading.checking", { defaultValue: "Checking for updates" });
      case Phase.CheckError:
        return checkTimedOut
          ? t("updater.heading.checkTimedOut", { defaultValue: "Update check timed out" })
          : t("updater.heading.checkFailed", { defaultValue: "Update check failed" });
      case Phase.Downloading: return t("updater.heading.downloading");
      case Phase.Installing:  return t("updater.heading.installing");
      case Phase.Done:        return t("updater.heading.restarting");
      case Phase.Error:       return t("updater.heading.failed");
      default:                return t("updater.heading.available");
    }
  }, [phase, checkTimedOut, t]);

  const subtitle = useMemo((): string => {
    if (phase === Phase.Checking) return t("updater.subtitle.checking");
    if (phase === Phase.CheckError) {
      return checkTimedOut
        ? t("updater.subtitle.checkTimedOut", {
            defaultValue: "Update check timed out. Please retry or skip to open the app.",
          })
        : t("updater.subtitle.checkFailed", {
            defaultValue: "Update check failed. Please retry or skip to open the app.",
          });
    }
    if (phase !== Phase.Idle) return t("updater.subtitle.restarting");
    if (!info) return t("updater.subtitle.checking");
    if (forced) return "当前版本与最新版差距过大，请先更新后继续使用。";
    if (autoInstall) return t("updater.subtitle.autoInstall");
    return t("updater.subtitle.ready");
  }, [phase, checkTimedOut, info, forced, autoInstall, t]);

  const progressText = useMemo((): string => {
    if (phase === Phase.Installing) return t("updater.progress.installing");
    if (percent == null) return t("updater.progress.starting");
    return `${percent}%`;
  }, [phase, percent, t]);

  const progressFillStyle =
    phase === Phase.Checking || percent == null ? undefined : { width: `${percent}%` };

  const renderCloseButton = (extraClass?: string) => (
    <button
      type="button"
      className={extraClass ? `${styles.closeBtn} ${extraClass}` : styles.closeBtn}
      onClick={onLater}
      aria-label={t("updater.closeAriaLabel")}
      disabled={busy || forced}
      title={forced ? "当前版本必须更新" : busy ? t("updater.busyTitle") : t("updater.closeAriaLabel")}
    >
      <WindowCloseIcon width={12} height={12} aria-hidden="true" />
    </button>
  );

  const titleBar = (
    <div className={styles.titleBar} data-tauri-drag-region>
      <div className={styles.titleSection} data-tauri-drag-region>
        <BrandLogo size={16} />
        <span className={styles.appTitle}>{t("brand")}</span>
      </div>
      {renderCloseButton()}
    </div>
  );

  if (phase === Phase.Checking) {
    return (
      <div className={`${styles.root} ${styles.splash}`} data-tauri-drag-region>
        {renderCloseButton(styles.splashCloseBtn)}
        <div className={styles.splashBody} data-tauri-drag-region>
          <BrandLogo size={44} />
          <p className={styles.splashStatus}>{heading}</p>
          <div className={styles.splashProgressWrap}>
            <div className={styles.progressBar}>
              <div className={`${styles.progressFill} ${styles.indeterminate}`} />
            </div>
          </div>
        </div>
        <div className={styles.splashFooter}>
          <button
            type="button"
            className={styles.splashSkipBtn}
            onClick={onLater}
          >
            {t("updater.skipCheckBtn", { defaultValue: "Skip & open app" })}
          </button>
        </div>
      </div>
    );
  }

  if (phase === Phase.CheckError) {
    return (
      <div className={styles.root}>
        {titleBar}
        <div className={styles.dialogBody}>
          <h1 className={styles.title}>{heading}</h1>
          <p className={styles.subtitle}>{subtitle}</p>
          {error && <div className={styles.error}>{error}</div>}
        </div>
        <div className={styles.dialogFooter}>
          <div className={styles.actions}>
            <button
              type="button"
              className={`${styles.btn} ${styles.btnSecondary}`}
              onClick={onLater}
            >
              {t("updater.skipCheckBtn", { defaultValue: "Skip & open app" })}
            </button>
            <button
              type="button"
              className={`${styles.btn} ${styles.btnPrimary}`}
              onClick={onRetryCheck}
            >
              {t("updater.retryBtn")}
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className={styles.root}>
      {titleBar}
      <div className={styles.dialogHeader}>
        <div className={styles.dialogTitleRow}>
          <h1 className={styles.title}>{heading}</h1>
          {info && (
            <span className={styles.versionDiff}>
              <span className={styles.versionTag}>v{info.current_version}</span>
              <span className={styles.versionArrow} aria-hidden="true">&rarr;</span>
              <span className={`${styles.versionTag} ${styles.versionNext}`}>v{info.version}</span>
            </span>
          )}
        </div>
        <p className={styles.subtitle}>{subtitle}</p>
      </div>

      <div className={styles.dialogBody}>
        {notesHtml && phase === Phase.Idle && !autoInstall && (
          <div
            className={styles.notes}
            onClick={onNotesClick}
            dangerouslySetInnerHTML={{ __html: notesHtml }}
          />
        )}

        {error && <div className={styles.error}>{error}</div>}

        {busy && (
          <div className={styles.progressWrap}>
            <div className={`${styles.progressBar} ${styles.progressBarDownload}`}>
              <div
                className={`${styles.progressFill} ${
                  percent == null ? styles.indeterminate : ""
                }`}
                style={progressFillStyle}
              />
            </div>
            <div className={styles.progressLabel}>
              <span>{progressText}</span>
              {phase === Phase.Downloading && speedBps > 0 && (
                <span>{formatSpeed(speedBps)}</span>
              )}
            </div>
          </div>
        )}
      </div>

      {(!autoInstall || phase === Phase.Error) && (
        <div className={styles.dialogFooter}>
          <div className={styles.footerLeft}>
            {!forced && info && phase === Phase.Idle && (
              <button
                type="button"
                className={styles.skipLink}
                onClick={() => setSkipVersion((v) => !v)}
                aria-pressed={skipVersion}
              >
                {skipVersion
                  ? t("updater.skipActive", { version: info.version })
                  : t("updater.skipInactive", { version: info.version })}
              </button>
            )}
          </div>
          <div className={styles.actions}>
            {!forced && (
              <button
                type="button"
                className={`${styles.btn} ${styles.btnSecondary}`}
                onClick={onLater}
                disabled={busy}
              >
                {phase === Phase.Error ? t("updater.closeBtn") : t("updater.laterBtn")}
              </button>
            )}
            <button
              type="button"
              className={`${styles.btn} ${styles.btnPrimary}`}
              onClick={onInstall}
              disabled={!info || busy || phase === Phase.Done}
            >
              {phase === Phase.Error ? t("updater.retryBtn") : t("updater.updateNowBtn")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
