import { HeadphonesIcon, HeadphonesOffIcon, MicIcon, MicOffIcon, PhoneOffIcon } from "../../../icons";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../store";
import styles from "./MobileCallControls.module.css";

/**
 * Discord-style voice status & quick controls bar shown below the chat header
 * on narrow / mobile viewports when the user is in a voice call.
 */
export default function MobileCallControls() {
  const { t } = useTranslation("chat");
  const voiceState = useAppStore((s) => s.voiceState);
  const inCall = useAppStore((s) => s.inCall);
  const currentChannel = useAppStore((s) => s.currentChannel);
  const channels = useAppStore((s) => s.channels);
  const toggleMute = useAppStore((s) => s.toggleMute);
  const toggleDeafen = useAppStore((s) => s.toggleDeafen);
  const disableVoice = useAppStore((s) => s.disableVoice);

  if (!inCall) return null;

  const isActive = voiceState === "active";
  const isInactive = voiceState === "inactive";
  const muteTitle = isActive ? t("callControls.mute") : t("callControls.unmute");
  const channelName = channels.find((c) => c.id === currentChannel)?.name;

  return (
    <div className={styles.bar}>
      <div className={styles.status}>
        <span className={`${styles.dot} ${isInactive ? styles.dotMuted : ""}`} />
        <span className={styles.channelLabel}>
          {channelName ?? t("header.unknown")}
        </span>
      </div>
      <div className={styles.actions}>
        <button
          type="button"
          className={`${styles.btn} ${isActive ? styles.btnActive : ""}`}
          onClick={toggleMute}
          title={muteTitle}
          aria-label={muteTitle}
        >
          {isActive ? (
            <MicIcon width={18} height={18} />
          ) : (
            <MicOffIcon width={18} height={18} />
          )}
        </button>
        <button
          type="button"
          className={`${styles.btn} ${isInactive ? "" : styles.btnActive}`}
          onClick={toggleDeafen}
          title={isInactive ? t("callControls.undeafen") : t("callControls.deafen")}
          aria-label={isInactive ? t("callControls.undeafen") : t("callControls.deafen")}
        >
          {isInactive ? (
            <HeadphonesOffIcon width={18} height={18} />
          ) : (
            <HeadphonesIcon width={18} height={18} />
          )}
        </button>
        <button
          type="button"
          className={`${styles.btn} ${styles.btnHangup}`}
          onClick={disableVoice}
          title={t("sidebar:channelSidebar.endCall", { defaultValue: "Disconnect" })}
          aria-label={t("sidebar:channelSidebar.endCall", { defaultValue: "Disconnect" })}
        >
          <PhoneOffIcon width={18} height={18} />
        </button>
      </div>
    </div>
  );
}
