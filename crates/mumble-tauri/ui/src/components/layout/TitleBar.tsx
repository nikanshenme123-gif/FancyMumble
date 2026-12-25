import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { MaximizeIcon, MinimizeIcon, WindowCloseIcon } from "../../icons";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isDesktopPlatform } from "../../utils/platform";
import { getPreferences } from "../../preferencesStorage";
import pkg from "../../../package.json";
import BrandLogo from "../elements/BrandLogo";
import ServerTabsBar from "./ServerTabsBar";
import styles from "./TitleBar.module.css";

export default function TitleBar() {
  const { t } = useTranslation("common");
  const [appVersion, setAppVersion] = useState<string>(pkg.version);
  const [pendingUpdate, setPendingUpdate] = useState<string | null>(null);

  useEffect(() => {
    if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
      return;
    }
    let cancelled = false;
    getVersion()
      .then((v) => {
        if (!cancelled && v) setAppVersion(v);
      })
      .catch(() => {});

    const refreshPending = () => {
      invoke<{ version?: string } | null>("updater_pending")
        .then((u) => {
          if (!cancelled) setPendingUpdate(u?.version ?? null);
        })
        .catch(() => {});
    };
    refreshPending();
    const unlistenReveal = listen("main-window-revealed", refreshPending);
    const unlistenResult = listen<{ version?: string }>("updater://check-result", (ev) => {
      if (!cancelled && ev.payload?.version) setPendingUpdate(ev.payload.version);
    });
    const onPreviewUpdate = (ev: Event) => {
      const detail = (ev as CustomEvent<string | null>).detail;
      if (!cancelled) setPendingUpdate(detail ?? null);
    };
    window.addEventListener("dev-preview-update-badge", onPreviewUpdate);

    return () => {
      cancelled = true;
      void unlistenReveal.then((fn) => fn());
      void unlistenResult.then((fn) => fn());
      window.removeEventListener("dev-preview-update-badge", onPreviewUpdate);
    };
  }, []);

  useEffect(() => {
    if (typeof window === "undefined" || "__TAURI_INTERNALS__" in window) {
      return;
    }
    const onPreviewUpdate = (ev: Event) => {
      const detail = (ev as CustomEvent<string | null>).detail;
      setPendingUpdate(detail ?? null);
    };
    window.addEventListener("dev-preview-update-badge", onPreviewUpdate);
    return () => window.removeEventListener("dev-preview-update-badge", onPreviewUpdate);
  }, []);

  // On mobile (Android/iOS) there is no custom title bar - the OS
  // provides its own status bar and navigation.
  if (!isDesktopPlatform()) {
    return null;
  }

  const getAppWindow = () => {
    try {
      return getCurrentWindow();
    } catch {
      return null;
    }
  };

  const handleMinimize = async () => {
    await getAppWindow()?.minimize();
  };

  const handleMaximize = async () => {
    await getAppWindow()?.toggleMaximize();
  };

  const handleClose = async () => {
    const appWindow = getAppWindow();
    if (!appWindow) return;
    if (appWindow.label !== "main") {
      await appWindow.close();
      return;
    }
    try {
      const prefs = await getPreferences();
      const action = prefs.closeAction ?? "ask";
      if (action === "tray" || action === "quit") {
        await invoke("execute_close_action", { action });
        return;
      }
    } catch {
      // Fallback to asking the user if preferences could not be loaded.
    }
    window.dispatchEvent(new CustomEvent("open-close-confirm"));
  };

  return (
    <div className={styles.titleBar} data-tauri-drag-region>
      <div className={styles.titleSection} data-tauri-drag-region>
        <div className={styles.logo}>
          <BrandLogo size={18} />
        </div>
        <span className={styles.title}>{t("brand")}</span>
        <span className={styles.version} data-tauri-drag-region>
          v{appVersion}
        </span>
        {pendingUpdate && (
          <button
            type="button"
            className={styles.updateBadge}
            onClick={() => {
              void invoke("updater_open").catch(() => {});
            }}
            title={`发现新版本 v${pendingUpdate}，点击更新`}
            data-testid="titlebar-update-badge"
          >
            有新版本 v{pendingUpdate}
          </button>
        )}
      </div>

      <div className={styles.tabsSection} data-tauri-drag-region>
        <ServerTabsBar />
      </div>

      <div className={styles.controls}>
        <button
          className={styles.controlBtn}
          onClick={handleMinimize}
          aria-label={t("actions.minimize")}
        >
          <MinimizeIcon width={12} height={12} />
        </button>
        <button
          className={styles.controlBtn}
          onClick={handleMaximize}
          aria-label={t("actions.maximize")}
        >
          <MaximizeIcon width={12} height={12} />
        </button>
        <button
          className={`${styles.controlBtn} ${styles.closeBtn}`}
          onClick={handleClose}
          aria-label={t("actions.close")}
        >
          <WindowCloseIcon width={12} height={12} />
        </button>
      </div>
    </div>
  );
}
