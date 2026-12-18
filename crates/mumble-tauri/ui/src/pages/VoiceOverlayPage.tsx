/**
 * VoiceOverlayPage - transparent, always-on-top Liquid Glass HUD rendered inside
 * the `voice-overlay` desktop window. Supports automatic horizontal/vertical layout
 * switching near screen edges, auto-show/hide when main client goes to background,
 * and drag-to-reposition when unlocked.
 */
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type CSSProperties,
  type MouseEvent,
} from "react";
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

const MAX_VISIBLE_HORIZONTAL = 6;
const MAX_VISIBLE_VERTICAL = 8;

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
  const isUnlocked = payload?.locked === false;

  const { visibleMembers, overflowCount } = useMemo(() => {
    if (!payload) return { visibleMembers: [] as VoiceOverlayMember[], overflowCount: 0 };
    const filtered = payload.only_speaking
      ? payload.members.filter(
          (m) => m.talking || (m.is_self && (m.muted || m.deafened)),
        )
      : payload.members;
    const cap = isHorizontal ? MAX_VISIBLE_HORIZONTAL : MAX_VISIBLE_VERTICAL;
    return {
      visibleMembers: filtered.slice(0, cap),
      overflowCount: Math.max(0, filtered.length - cap),
    };
  }, [payload, isHorizontal]);

  const handleLock = useCallback(() => {
    invoke("set_voice_overlay_locked", { locked: true }).catch(() => {});
  }, []);

  // Allow pressing Escape while unlocked to quickly lock and restore click-through.
  useEffect(() => {
    if (!isUnlocked) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        handleLock();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isUnlocked, handleLock]);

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

  if (!payload || (visibleMembers.length === 0 && !isUnlocked)) {
    return <div className={styles.root} />;
  }

  const layout: VoiceOverlayLayout = payload.layout ?? "vertical";
  const dockEdge: VoiceOverlayDockEdge = payload.dock_edge ?? "left";
  const alignClass = getAlignClass(layout, dockEdge, payload.position);
  const opacity = Math.min(0.92, Math.max(0.24, payload.opacity ?? 0.52));
  const isRightAligned = !isHorizontal && dockEdge === "right";
  const rootStyle = {
    "--overlay-alpha": opacity.toFixed(2),
    "--overlay-header-alpha": Math.max(0.24, opacity * 0.78).toFixed(2),
  } as CSSProperties;

  return (
    <div
      className={`${styles.root} ${alignClass} ${isUnlocked ? styles.rootUnlocked : ""}`}
      style={rootStyle}
      onMouseDown={(e) => void handleMouseDown(e)}
    >
      <div className={`${styles.stack} ${isHorizontal ? styles.stackHorizontal : ""}`}>
        {isUnlocked && (
          <div className={styles.dragBar}>
            <span className={styles.dragHint}>
              <GripVerticalIcon width={12} height={12} />
              <span>{isHorizontal ? "横排模式 · 拖动移位" : "拖动 · 贴上下边变横排"}</span>
            </span>
            <button
              type="button"
              className={styles.lockBtn}
              onClick={handleLock}
              title="锁定悬浮窗并恢复鼠标穿透 (Esc)"
            >
              <LockIcon width={11} height={11} />
              <span>锁定</span>
            </button>
          </div>
        )}

        {!isHorizontal && payload.channel_name && !payload.only_speaking && (
          <div
            className={`${styles.channelHeader} ${
              isRightAligned ? styles.channelHeaderRight : ""
            }`}
          >
            <span className={styles.channelDot} />
            <span className={styles.channelName}>{payload.channel_name}</span>
            {payload.members.length > 0 && (
              <span className={styles.channelCount}>{payload.members.length}</span>
            )}
          </div>
        )}

        <div className={isHorizontal ? styles.pillRow : styles.pillColumn}>
          {visibleMembers.length === 0 && isUnlocked ? (
            <div className={styles.pill}>
              <span
                className={`${styles.avatar} ${styles.avatarTalking}`}
                style={{ backgroundColor: "#30d158" }}
              >
                F
              </span>
              <span className={styles.name}>语音悬浮窗 · 拖动调整位置</span>
            </div>
          ) : (
            <>
              {visibleMembers.map((member) => {
                const initial = (member.name.trim()[0] ?? "?").toUpperCase();
                return (
                  <div
                    key={member.session}
                    className={`${styles.pill} ${isHorizontal ? styles.pillCompact : ""} ${
                      member.talking ? styles.pillTalking : ""
                    } ${member.muted || member.deafened ? styles.pillMuted : ""}`}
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
                        <span />
                      </span>
                    )}
                    {member.deafened ? (
                      <span className={styles.stateIcon} aria-label="已拒听">
                        <HeadphonesOffIcon width={13} height={13} />
                      </span>
                    ) : member.muted ? (
                      <span className={styles.stateIcon} aria-label="已静音">
                        <MicOffIcon width={13} height={13} />
                      </span>
                    ) : null}
                  </div>
                );
              })}
              {overflowCount > 0 && (
                <div className={styles.overflowPill} aria-label={`还有 ${overflowCount} 位成员`}>
                  +{overflowCount}
                </div>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
