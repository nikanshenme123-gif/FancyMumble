import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { findDuplicateShortcuts, type ShortcutBindings } from "./shortcutHelpers";
import { ShortcutRecorder, Toggle } from "./SharedControls";
import UserShortcutsSection from "./UserShortcutsSection";
import styles from "./SettingsPage.module.css";
import panelStyles from "./ShortcutsPanel.module.css";
import { registerSettings } from "./settingsSearchRegistry";

registerSettings("shortcuts")
  .add("shortcuts.builtinTitle", ["keybinds", "hotkeys", "keyboard", "push to talk"])
  .add("shortcuts.voicePriority", ["shout", "voice target", "priority"]);

interface Props {
  shortcuts: ShortcutBindings;
  onChangeShortcut: (key: keyof ShortcutBindings, value: string) => void;
  onResetShortcuts?: () => void;
  shortcutErrors?: Partial<Record<keyof ShortcutBindings, string>>;
  voicePriorityChildren?: boolean;
  voicePriorityLinks?: boolean;
  onToggleVoicePriorityChildren?: () => void;
  onToggleVoicePriorityLinks?: () => void;
  isExpert?: boolean;
}

function ShortcutGroup({
  title,
  children,
}: {
  title: string;
  children: React.ReactNode;
}) {
  return (
    <section className={styles.section}>
      <h3 className={styles.sectionTitle}>{title}</h3>
      <div className={styles.shortcutList}>{children}</div>
    </section>
  );
}

export function ShortcutsPanel({
  shortcuts,
  onChangeShortcut,
  onResetShortcuts,
  shortcutErrors = {},
  voicePriorityChildren = true,
  voicePriorityLinks = true,
  onToggleVoicePriorityChildren,
  onToggleVoicePriorityLinks,
  isExpert,
}: Props) {
  const { t } = useTranslation("settings");
  const duplicates = useMemo(() => findDuplicateShortcuts(shortcuts), [shortcuts]);

  const errorFor = (key: keyof ShortcutBindings): string | null => {
    const msgs: string[] = [];
    const dup = duplicates[key];
    if (dup && dup.length > 0) {
      const names = dup.map((other) => t(`shortcuts.${other}`, { defaultValue: other })).join(", ");
      msgs.push(
        t("shortcuts.conflictDuplicate", {
          actions: names,
          defaultValue: `Conflicts with: ${names}`,
        }),
      );
    }
    if (shortcutErrors[key]) {
      msgs.push(
        t("shortcuts.conflictGlobal", {
          error: shortcutErrors[key],
          defaultValue: `Global shortcut unavailable (used by another app): ${shortcutErrors[key]}`,
        }),
      );
    }
    return msgs.length > 0 ? msgs.join(" · ") : null;
  };

  return (
    <>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
        <h2 className={styles.panelTitle} style={{ margin: 0 }}>{t("shortcuts.panelTitle")}</h2>
        {onResetShortcuts && (
          <button type="button" className={styles.ghostBtn} onClick={onResetShortcuts}>
            {t("shortcuts.resetDefaults", { defaultValue: "Reset to defaults" })}
          </button>
        )}
      </div>
      <p
        className={styles.fieldHint}
        dangerouslySetInnerHTML={{ __html: t("shortcuts.globalHint") }}
      />

      <ShortcutGroup title={t("shortcuts.groupVoiceGlobal")}>
        <ShortcutRecorder
          label={t("shortcuts.pushToTalk")}
          value={shortcuts.pushToTalk}
          error={errorFor("pushToTalk")}
          onChange={(v) => onChangeShortcut("pushToTalk", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.toggleMute")}
          value={shortcuts.toggleMute}
          error={errorFor("toggleMute")}
          onChange={(v) => onChangeShortcut("toggleMute", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.toggleDeafen")}
          value={shortcuts.toggleDeafen}
          error={errorFor("toggleDeafen")}
          onChange={(v) => onChangeShortcut("toggleDeafen", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.voicePriority")}
          value={shortcuts.voicePriority}
          error={errorFor("voicePriority")}
          onChange={(v) => onChangeShortcut("voicePriority", v)}
        />
      </ShortcutGroup>

      {(onToggleVoicePriorityChildren || onToggleVoicePriorityLinks) && (
        <section className={styles.section}>
          <h3 className={styles.sectionTitle}>
            {t("shortcuts.voicePriorityRouting", { defaultValue: "Voice Priority Shout Scope" })}
          </h3>
          <p className={styles.fieldHint}>
            {t("shortcuts.voicePriorityRoutingHint", {
              defaultValue:
                "When holding the Voice Priority key, broadcast via Mumble VoiceTarget to your current channel and optionally include sub-channels or linked channels.",
            })}
          </p>
          {onToggleVoicePriorityChildren && (
            <div className={styles.toggleRow}>
              <div className={styles.toggleInfo}>
                <span className={styles.fieldLabel}>
                  {t("shortcuts.voicePriorityChildren", { defaultValue: "Include sub-channels" })}
                </span>
              </div>
              <Toggle checked={voicePriorityChildren} onChange={onToggleVoicePriorityChildren} />
            </div>
          )}
          {onToggleVoicePriorityLinks && (
            <div className={styles.toggleRow}>
              <div className={styles.toggleInfo}>
                <span className={styles.fieldLabel}>
                  {t("shortcuts.voicePriorityLinks", { defaultValue: "Include linked channels" })}
                </span>
              </div>
              <Toggle checked={voicePriorityLinks} onChange={onToggleVoicePriorityLinks} />
            </div>
          )}
        </section>
      )}

      <ShortcutGroup title={t("shortcuts.groupVoiceApp")}>
        <ShortcutRecorder
          label={t("shortcuts.toggleActivationMode")}
          value={shortcuts.toggleActivationMode}
          error={errorFor("toggleActivationMode")}
          onChange={(v) => onChangeShortcut("toggleActivationMode", v)}
        />
      </ShortcutGroup>

      <ShortcutGroup title={t("shortcuts.groupNavigation")}>
        <ShortcutRecorder
          label={t("shortcuts.moveChannelUp")}
          value={shortcuts.moveChannelUp}
          error={errorFor("moveChannelUp")}
          onChange={(v) => onChangeShortcut("moveChannelUp", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.moveChannelDown")}
          value={shortcuts.moveChannelDown}
          error={errorFor("moveChannelDown")}
          onChange={(v) => onChangeShortcut("moveChannelDown", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.jumpToRootChannel")}
          value={shortcuts.jumpToRootChannel}
          error={errorFor("jumpToRootChannel")}
          onChange={(v) => onChangeShortcut("jumpToRootChannel", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.toggleChannelSidebar")}
          value={shortcuts.toggleChannelSidebar}
          error={errorFor("toggleChannelSidebar")}
          onChange={(v) => onChangeShortcut("toggleChannelSidebar", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.toggleMemberPanel")}
          value={shortcuts.toggleMemberPanel}
          error={errorFor("toggleMemberPanel")}
          onChange={(v) => onChangeShortcut("toggleMemberPanel", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.quickChannelSearch")}
          value={shortcuts.openQuickSearch}
          error={errorFor("openQuickSearch")}
          onChange={(v) => onChangeShortcut("openQuickSearch", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.openQuickSwitcher")}
          value={shortcuts.openQuickSwitcher}
          error={errorFor("openQuickSwitcher")}
          onChange={(v) => onChangeShortcut("openQuickSwitcher", v)}
        />
      </ShortcutGroup>

      <ShortcutGroup title={t("shortcuts.groupWindow")}>
        <ShortcutRecorder
          label={t("shortcuts.openSettings")}
          value={shortcuts.openSettings}
          error={errorFor("openSettings")}
          onChange={(v) => onChangeShortcut("openSettings", v)}
        />
        <ShortcutRecorder
          label={t("shortcuts.toggleFullscreen")}
          value={shortcuts.toggleFullscreen}
          error={errorFor("toggleFullscreen")}
          onChange={(v) => onChangeShortcut("toggleFullscreen", v)}
        />
        {isExpert && (
          <ShortcutRecorder
            label={t("shortcuts.toggleDevOverlay")}
            value={shortcuts.toggleDevOverlay}
            error={errorFor("toggleDevOverlay")}
            onChange={(v) => onChangeShortcut("toggleDevOverlay", v)}
          />
        )}
      </ShortcutGroup>

      <UserShortcutsSection />

      <section className={styles.section}>
        <h3 className={styles.sectionTitle}>{t("shortcuts.builtinTitle")}</h3>
        <p className={styles.fieldHint}>{t("shortcuts.builtinHint")}</p>
        <table className={panelStyles.builtinTable}>
          <tbody>
            <tr><td>{t("shortcuts.builtinFocusComposer")}</td><td><kbd>Tab</kbd></td></tr>
            <tr><td>{t("shortcuts.builtinSendMessage")}</td><td><kbd>Enter</kbd></td></tr>
            <tr><td>{t("shortcuts.builtinNewLine")}</td><td><kbd>Shift+Enter</kbd></td></tr>
            <tr><td>{t("shortcuts.builtinEditLast")}</td><td><kbd>ArrowUp</kbd> {t("shortcuts.builtinEditLastHint")}</td></tr>
            <tr><td>{t("shortcuts.builtinBold")}</td><td><kbd>Ctrl+B</kbd></td></tr>
            <tr><td>{t("shortcuts.builtinItalic")}</td><td><kbd>Ctrl+I</kbd></td></tr>
            <tr><td>{t("shortcuts.builtinInlineCode")}</td><td><kbd>Ctrl+E</kbd></td></tr>
            <tr><td>{t("shortcuts.builtinEmojiPicker")}</td><td>Type <kbd>:</kbd> {t("shortcuts.builtinEmojiHint")}</td></tr>
            <tr><td>{t("shortcuts.builtinMentionPicker")}</td><td>Type <kbd>@</kbd> {t("shortcuts.builtinMentionHint")}</td></tr>
          </tbody>
        </table>
      </section>
    </>
  );
}

