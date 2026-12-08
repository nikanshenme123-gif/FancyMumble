/**
 * VoiceOverlayPage - transparent, click-through, always-on-top HUD rendered
 * inside the `voice-overlay` desktop window so players can see who is speaking
 * in the current voice channel without alt-tabbing out of a game.
 */
import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { HeadphonesOffIcon, MicOffIcon } from "../icons";
import { colorFor } from "../utils/format";
import type { VoiceOverlayPosition } from "../types";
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
}

const ALIGN_CLASS: Record<VoiceOverlayPosition, string> = {
  "top-left": styles.alignTopLeft,
  "top-right": styles.alignTopRight,
  "bottom-left": styles.alignBottomLeft,
  "bottom-right": styles.alignBottomRight,
};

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

  const visibleMembers = useMemo(() => {
    if (!payload) return [];
    if (!payload.only_speaking) return payload.members;
    // Keep active speakers visible, plus self when muted/deafened so players never forget.
    return payload.members.filter(
      (m) => m.talking || (m.is_self && (m.muted || m.deafened)),
    );
  }, [payload]);

  if (!payload || visibleMembers.length === 0) {
    return <div className={styles.root} />;
  }

  const alignClass = ALIGN_CLASS[payload.position] ?? styles.alignTopLeft;
  const opacity = Math.min(0.95, Math.max(0.3, payload.opacity ?? 0.78));
  const isRightAligned =
    payload.position === "top-right" || payload.position === "bottom-right";

  return (
    <div className={`${styles.root} ${alignClass}`}>
      <div className={styles.stack}>
        {payload.channel_name && !payload.only_speaking && (
          <div
            className={`${styles.channelHeader} ${
              isRightAligned ? styles.channelHeaderRight : ""
            }`}
            style={{ backgroundColor: `rgba(12, 15, 22, ${Math.max(0.25, opacity * 0.75)})` }}
          >
            <span className={styles.channelDot} />
            <span className={styles.channelName}>{payload.channel_name}</span>
          </div>
        )}
        {visibleMembers.map((member) => {
          const initial = (member.name.trim()[0] ?? "?").toUpperCase();
          return (
            <div
              key={member.session}
              className={`${styles.pill} ${member.talking ? styles.pillTalking : ""} ${
                member.muted || member.deafened ? styles.pillMuted : ""
              }`}
              style={{ backgroundColor: `rgba(15, 18, 26, ${opacity})` }}
            >
              <span
                className={`${styles.avatar} ${member.talking ? styles.avatarTalking : ""}`}
                style={{ backgroundColor: colorFor(member.name) }}
              >
                {initial}
              </span>
              <span className={styles.name}>{member.name}</span>
              {member.is_self && <span className={styles.selfBadge}>你</span>}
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
        })}
      </div>
    </div>
  );
}
