/**
 * VoiceOverlayPage - transparent, always-on-top Liquid Glass HUD rendered inside
 * the `voice-overlay` desktop window. Supports automatic horizontal/vertical layout
 * switching near screen edges, auto-show/hide when main client goes to background,
 * and drag-to-reposition when unlocked.
 */
import { useCallback, useEffect, useMemo, useState, type MouseEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { GripVerticalIcon, HeadphonesOffIcon, LockIcon, MicOffIcon } from "../icons";
import { colorFor } from "../utils/format";
import type {
  VoiceOverlayDockEdge,
  VoiceOverlayLayout,
  VoiceOverlayPosition,
} from "../types";
import styles from "./VoiceOverlayPage.module.css";

export interface VoiceOverlayMember {
  session: number;
  name: string;
  talking: boolean;
  muted: boolean;
  deafened: boolean;
  is_self: boolean;
}

export interface VoiceOverlayPayload {
  channel_name: string;
  members: VoiceOverlayMember[];
  only_speaking: boolean;
  opacity: number;
  position: VoiceOverlayPosition;
  locked?: boolean;
  layout?: VoiceOverlayLayout;
  dock_edge?: VoiceOverlayDockEdge;
}

function getAlignClass(
  layout: VoiceOverlayLayout,
  dockEdge: VoiceOverlayDockEdge,
  position: VoiceOverlayPosition,
): string {
  if (layout === "horizontal") {
    return dockEdge === "bottom" ? styles.alignBottomCenter : styles.alignTopCenter;
  }
  if (dockEdge === "right") {
    return position === "bottom-right" ? styles.alignBottomRight : styles.alignTopRight;
  }
  if (position === "top-left") return styles.alignTopLeft;
  if (position === "bottom-left") return styles.alignBottomLeft;
  return styles.alignLeftCenter;
}

export default function VoiceOverlayPage() {
  const [payload, setPayload] = useState<VoiceOverlayPayload | null>(null);

  useEffect(() => {
    const html = document.documentElement;
    const body = document.body;
    const prevHtmlBg = html.style.background;
    const prevBodyBg = body.style.background;
    html.style.background = "transparent";
    body.style.background = "transparent";
    return () => {
      html.style.background = prevHtmlBg;
      body.style.background = prevBodyBg;
    };
  }, []);

  useEffect(() => {
    let active = true;
    invoke<VoiceOverlayPayload | null>("get_voice_overlay_state")
      .then((initial) => {
        if (active && initial) setPayload(initial);
      })
      .catch(() => {});

    const unlistenPromise = listen<VoiceOverlayPayload>(
      "voice-overlay-update",
      (ev) => {
        if (active) setPayload(ev.payload);
      },
    );

    return () => {
      active = false;
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  const isHorizontal = payload?.layout === "horizontal";

  const visibleMembers = useMemo(() => {
    if (!payload) return [];
    const base = payload.only_speaking
      ? payload.members.filter(
          (m) => m.talking || (m.is_self && (m.muted || m.deafened)),
        )
      : payload.members;
    return isHorizontal ? base.slice(0, 6) : base;
  }, [payload, isHorizontal]);

  const isUnlocked = payload?.locked === false;

  const handleMouseDown = useCallback(
    async (e: MouseEvent<HTMLDivElement>) => {
      if (!isUnlocked || e.button !== 0) return;
      if ((e.target as HTMLElement).closest("button")) return;
      try {
        await getCurrentWindow().startDragging();
      } catch {
        // Ignore drag errors on unsupported backends.
      }
      invoke("save_voice_overlay_position").catch(() => {});
    },
    [isUnlocked],
  );

  const handleMouseUp = useCallback(() => {
    if (!isUnlocked) return;
    invoke("save_voice_overlay_position").catch(() => {});
  }, [isUnlocked]);

  const handleLock = useCallback(() => {
    invoke("set_voice_overlay_locked", { locked: true }).catch(() => {});
  }, []);

  if (!payload || (visibleMembers.length === 0 && !isUnlocked)) {
    return <div className={styles.root} />;
  }

  const layout: VoiceOverlayLayout = payload.layout ?? "vertical";
  const dockEdge: VoiceOverlayDockEdge = payload.dock_edge ?? "left";
  const alignClass = getAlignClass(layout, dockEdge, payload.position);
  const opacity = Math.min(0.95, Math.max(0.3, payload.opacity ?? 0.78));
  const isRightAligned = !isHorizontal && dockEdge === "right";

  return (
    <div
      className={`${styles.root} ${alignClass} ${isUnlocked ? styles.rootUnlocked : ""}`}
      onMouseDown={(e) => void handleMouseDown(e)}
      onMouseUp={handleMouseUp}
    >
      <div className={`${styles.stack} ${isHorizontal ? styles.stackHorizontal : ""}`}>
        {isUnlocked && (
          <div className={styles.dragBar}>
            <span className={styles.dragHint}>
              <GripVerticalIcon width={12} height={12} />
              <span>{isHorizontal ? "横排模式 · 拖动改位置" : "拖动 · 移至上下变横排"}</span>
            </span>
            <button
              type="button"
              className={styles.lockBtn}
              onClick={handleLock}
              title="锁定悬浮窗并恢复鼠标穿透"
            >
              <LockIcon width={11} height={11} />
              <span>锁定穿透</span>
            </button>
          </div>
        )}

        {!isHorizontal && payload.channel_name && !payload.only_speaking && (
          <div
            className={`${styles.channelHeader} ${
              isRightAligned ? styles.channelHeaderRight : ""
            }`}
            style={{ backgroundColor: `rgba(18, 22, 34, ${Math.max(0.28, opacity * 0.76)})` }}
          >
            <span className={styles.channelDot} />
            <span className={styles.channelName}>{payload.channel_name}</span>
          </div>
        )}

        <div className={isHorizontal ? styles.pillRow : styles.pillColumn}>
          {visibleMembers.length === 0 && isUnlocked ? (
            <div
              className={styles.pill}
              style={{ backgroundColor: `rgba(22, 27, 40, ${opacity})` }}
            >
              <span
                className={`${styles.avatar} ${styles.avatarTalking}`}
                style={{ backgroundColor: "#30d158" }}
              >
                F
              </span>
              <span className={styles.name}>开黑悬浮窗 · 拖动调整位置</span>
            </div>
          ) : (
            visibleMembers.map((member) => {
              const initial = (member.name.trim()[0] ?? "?").toUpperCase();
              return (
                <div
                  key={member.session}
                  className={`${styles.pill} ${isHorizontal ? styles.pillCompact : ""} ${
                    member.talking ? styles.pillTalking : ""
                  } ${member.muted || member.deafened ? styles.pillMuted : ""}`}
                  style={{ backgroundColor: `rgba(22, 27, 40, ${opacity})` }}
                >
                  <span
                    className={`${styles.avatar} ${member.talking ? styles.avatarTalking : ""}`}
                    style={{ backgroundColor: colorFor(member.name) }}
                  >
                    {initial}
                  </span>
                  <span className={styles.name}>{member.name}</span>
                  {member.is_self && !isHorizontal && (
                    <span className={styles.selfBadge}>你</span>
                  )}
                  {member.talking && (
                    <span className={styles.eqBars} aria-hidden="true">
                      <span />
                      <span />
                      <span />
                    </span>
                  )}
                  {member.deafened ? (
                    <span className={styles.stateIcon}>
                      <HeadphonesOffIcon width={12} height={12} />
                    </span>
                  ) : member.muted ? (
                    <span className={styles.stateIcon}>
                      <MicOffIcon width={12} height={12} />
                    </span>
                  ) : null}
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
