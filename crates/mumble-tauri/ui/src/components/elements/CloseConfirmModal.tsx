import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { updatePreferences } from "../../preferencesStorage";
import { isDesktopPlatform } from "../../utils/platform";
import { Modal } from "./Modal";
import styles from "./ConfirmDialog.module.css";

export const OPEN_CLOSE_CONFIRM_EVENT = "open-close-confirm";

export default function CloseConfirmModal() {
  const { t } = useTranslation("common");
  const [open, setOpen] = useState(false);
  const [rememberChoice, setRememberChoice] = useState(false);
  const [busy, setBusy] = useState(false);

  const handleClose = useCallback(() => {
    if (busy) return;
    setOpen(false);
  }, [busy]);

  useEffect(() => {
    if (!isDesktopPlatform()) return;
    const onOpen = () => {
      setRememberChoice(false);
      setBusy(false);
      setOpen(true);
    };
    window.addEventListener(OPEN_CLOSE_CONFIRM_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_CLOSE_CONFIRM_EVENT, onOpen);
  }, []);

  const handleAction = useCallback(
    async (action: "tray" | "quit") => {
      if (busy) return;
      setBusy(true);
      try {
        if (rememberChoice) {
          await updatePreferences({ closeAction: action });
        }
        setOpen(false);
        await invoke("execute_close_action", { action });
      } catch (e) {
        console.error("execute_close_action failed:", e);
        setBusy(false);
      }
    },
    [busy, rememberChoice],
  );

  if (!open || !isDesktopPlatform()) {
    return null;
  }

  return (
    <Modal onClose={handleClose} zIndex={10000}>
      <div
        className={styles.dialog}
        role="alertdialog"
        aria-labelledby="close-confirm-title"
        aria-describedby="close-confirm-body"
      >
        <h3 id="close-confirm-title" className={styles.title}>
          {t("closeConfirm.title", { defaultValue: "Close Fancy Mumble" })}
        </h3>
        <p id="close-confirm-body" className={styles.body}>
          {t("closeConfirm.body", {
            defaultValue:
              "Do you want to minimize to the system tray and keep running in the background, or quit completely?",
          })}
        </p>
        <label className={styles.checkboxRow}>
          <input
            type="checkbox"
            checked={rememberChoice}
            disabled={busy}
            onChange={(e) => setRememberChoice(e.target.checked)}
          />
          <span>
            {t("closeConfirm.remember", {
              defaultValue: "Remember my choice (set as default, don't ask again)",
            })}
          </span>
        </label>
        <p className={styles.body} style={{ marginTop: -8, marginBottom: 18, fontSize: 12 }}>
          {t("closeConfirm.rememberHint", {
            defaultValue: "You can change this anytime in Settings -> Advanced.",
          })}
        </p>
        <div className={styles.actions}>
          <button
            type="button"
            className={styles.cancelBtn}
            onClick={handleClose}
            disabled={busy}
          >
            {t("actions.cancel", { defaultValue: "Cancel" })}
          </button>
          <button
            type="button"
            className={`${styles.confirmBtn} ${styles.confirmBtnDanger}`}
            onClick={() => void handleAction("quit")}
            disabled={busy}
          >
            {t("closeConfirm.quitBtn", { defaultValue: "Quit completely" })}
          </button>
          <button
            type="button"
            className={styles.confirmBtn}
            onClick={() => void handleAction("tray")}
            disabled={busy}
          >
            {t("closeConfirm.trayBtn", { defaultValue: "Minimize to tray" })}
          </button>
        </div>
      </div>
    </Modal>
  );
}
