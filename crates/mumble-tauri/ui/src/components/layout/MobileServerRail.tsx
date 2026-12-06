import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { PlusIcon, SettingsIcon, UsersGroupIcon } from "../../icons";
import { useAppStore } from "../../store";
import type { SessionMeta } from "../../types";
import styles from "./MobileServerRail.module.css";

interface MobileServerRailProps {
  readonly onCloseDrawer?: () => void;
}

function serverInitial(meta: SessionMeta): string {
  const name = (meta.label || meta.host || meta.username || "S").trim();
  return name.slice(0, 2).toUpperCase();
}

function statusClass(status: SessionMeta["status"]): string {
  if (status === "connected") return styles.statusConnected;
  if (status === "connecting") return styles.statusConnecting;
  return styles.statusDisconnected;
}

/**
 * Discord-style vertical server switcher rail rendered on the left edge
 * of the mobile/narrow navigation drawer.
 */
export default function MobileServerRail({ onCloseDrawer }: MobileServerRailProps) {
  const { t } = useTranslation(["server", "common"]);
  const navigate = useNavigate();
  const sessions = useAppStore((s) => s.sessions);
  const activeServerId = useAppStore((s) => s.activeServerId);
  const switchServer = useAppStore((s) => s.switchServer);
  const sessionUnreadTotals = useAppStore((s) => s.sessionUnreadTotals);

  return (
    <nav className={styles.rail} aria-label={t("server:chooseServer")}>
      <div className={styles.serverList}>
        {sessions.map((meta) => {
          const active = meta.id === activeServerId;
          const unread = sessionUnreadTotals[meta.id] ?? 0;
          const label = meta.label || meta.host || "Server";
          return (
            <div key={meta.id} className={styles.itemWrap}>
              {active && <span className={styles.activePill} aria-hidden="true" />}
              <button
                type="button"
                className={`${styles.serverBtn} ${active ? styles.serverBtnActive : ""}`}
                onClick={() => {
                  if (!active) void switchServer(meta.id);
                }}
                title={label}
                aria-label={label}
                aria-current={active ? "page" : undefined}
              >
                <span>{serverInitial(meta)}</span>
                <span className={`${styles.statusDot} ${statusClass(meta.status)}`} />
                {unread > 0 && (
                  <span className={styles.unreadBadge}>
                    {unread > 99 ? "99+" : unread}
                  </span>
                )}
              </button>
            </div>
          );
        })}

        <div className={styles.itemWrap}>
          <button
            type="button"
            className={`${styles.serverBtn} ${styles.addBtn}`}
            onClick={() => {
              onCloseDrawer?.();
              navigate("/");
            }}
            title={t("server:actions.addServer", { defaultValue: "Add server" })}
            aria-label={t("server:actions.addServer", { defaultValue: "Add server" })}
          >
            <PlusIcon width={20} height={20} />
          </button>
        </div>
      </div>

      <div className={styles.footer}>
        <button
          type="button"
          className={styles.footerBtn}
          onClick={() => {
            onCloseDrawer?.();
            navigate("/friends");
          }}
          title={t("common:nav.friends", { defaultValue: "Friends" })}
          aria-label={t("common:nav.friends", { defaultValue: "Friends" })}
        >
          <UsersGroupIcon width={20} height={20} />
        </button>
        <button
          type="button"
          className={styles.footerBtn}
          onClick={() => {
            onCloseDrawer?.();
            navigate("/settings");
          }}
          title={t("common:nav.settings", { defaultValue: "Settings" })}
          aria-label={t("common:nav.settings", { defaultValue: "Settings" })}
        >
          <SettingsIcon width={20} height={20} />
        </button>
      </div>
    </nav>
  );
}
