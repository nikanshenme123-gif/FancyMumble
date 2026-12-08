/**
 * Synchronizes the desktop in-game voice overlay window (`voice-overlay`)
 * with user preferences and live channel/talking state from `useAppStore`.
 */
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useAppStore } from "../store";
import { getPreferences } from "../preferencesStorage";
import { isDesktopPlatform } from "../utils/platform";
import type { UserPreferences, VoiceOverlayPosition } from "../types";
import type { VoiceOverlayPayload } from "../pages/VoiceOverlayPage";

interface OverlayConfig {
  enabled: boolean;
  position: VoiceOverlayPosition;
  onlySpeaking: boolean;
  opacity: number;
}

const DEFAULT_OVERLAY: OverlayConfig = {
  enabled: false,
  position: "top-left",
  onlySpeaking: false,
  opacity: 0.78,
};

function readOverlayConfig(prefs: Partial<UserPreferences>): OverlayConfig {
  return {
    enabled: prefs.voiceOverlayEnabled ?? false,
    position: prefs.voiceOverlayPosition ?? "top-left",
    onlySpeaking: prefs.voiceOverlayOnlySpeaking ?? false,
    opacity: prefs.voiceOverlayOpacity ?? 0.78,
  };
}

function buildPayload(cfg: OverlayConfig): VoiceOverlayPayload {
  const s = useAppStore.getState();
  if (s.status !== "connected" || s.currentChannel === null) {
    return {
      channel_name: "",
      members: [],
      only_speaking: cfg.onlySpeaking,
      opacity: cfg.opacity,
      position: cfg.position,
    };
  }
  const channel = s.channels.find((c) => c.id === s.currentChannel);
  const members = s.users
    .filter((u) => u.channel_id === s.currentChannel)
    .sort((a, b) => {
      if (a.session === s.ownSession) return -1;
      if (b.session === s.ownSession) return 1;
      return a.name.localeCompare(b.name);
    })
    .slice(0, 10)
    .map((u) => {
      const isSelf = u.session === s.ownSession;
      const muted = isSelf
        ? s.voiceState !== "active"
        : u.self_mute || u.mute || u.suppress;
      const deafened = isSelf
        ? s.voiceState === "inactive"
        : u.self_deaf || u.deaf;
      return {
        session: u.session,
        name: u.name,
        talking: s.talkingSessions.has(u.session),
        muted,
        deafened,
        is_self: isSelf,
      };
    });

  return {
    channel_name: channel?.name ?? "",
    members,
    only_speaking: cfg.onlySpeaking,
    opacity: cfg.opacity,
    position: cfg.position,
  };
}

export function useVoiceOverlaySync(): void {
  const [cfg, setCfg] = useState<OverlayConfig>(DEFAULT_OVERLAY);
  const cfgRef = useRef<OverlayConfig>(DEFAULT_OVERLAY);
  cfgRef.current = cfg;

  useEffect(() => {
    if (!isDesktopPlatform()) return;
    getPreferences()
      .then((prefs) => setCfg(readOverlayConfig(prefs)))
      .catch(() => {});

    const onPrefsChanged = (e: Event) => {
      const detail = (e as CustomEvent<Partial<UserPreferences>>).detail;
      if (!detail) return;
      setCfg((prev) => {
        const next: OverlayConfig = {
          enabled: detail.voiceOverlayEnabled ?? prev.enabled,
          position: detail.voiceOverlayPosition ?? prev.position,
          onlySpeaking: detail.voiceOverlayOnlySpeaking ?? prev.onlySpeaking,
          opacity: detail.voiceOverlayOpacity ?? prev.opacity,
        };
        if (
          next.enabled === prev.enabled &&
          next.position === prev.position &&
          next.onlySpeaking === prev.onlySpeaking &&
          next.opacity === prev.opacity
        ) {
          return prev;
        }
        return next;
      });
    };
    window.addEventListener("preferences-changed", onPrefsChanged);
    return () => {
      window.removeEventListener("preferences-changed", onPrefsChanged);
      invoke("close_voice_overlay").catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!isDesktopPlatform()) return;
    if (!cfg.enabled) {
      invoke("close_voice_overlay").catch(() => {});
      return;
    }

    invoke("open_voice_overlay", { position: cfg.position })
      .then(() =>
        invoke("update_voice_overlay", { payload: buildPayload(cfg) }),
      )
      .catch(() => {});
  }, [cfg.enabled, cfg.position]);

  useEffect(() => {
    if (!isDesktopPlatform() || !cfg.enabled) return;

    const pushUpdate = () => {
      invoke("update_voice_overlay", { payload: buildPayload(cfgRef.current) }).catch(
        () => {},
      );
    };
    pushUpdate();

    let lastStatus = useAppStore.getState().status;
    let lastUsers = useAppStore.getState().users;
    let lastChannels = useAppStore.getState().channels;
    let lastChannel = useAppStore.getState().currentChannel;
    let lastTalking = useAppStore.getState().talkingSessions;
    let lastOwnSession = useAppStore.getState().ownSession;
    let lastVoiceState = useAppStore.getState().voiceState;

    return useAppStore.subscribe((state) => {
      if (
        state.status === lastStatus &&
        state.users === lastUsers &&
        state.channels === lastChannels &&
        state.currentChannel === lastChannel &&
        state.talkingSessions === lastTalking &&
        state.ownSession === lastOwnSession &&
        state.voiceState === lastVoiceState
      ) {
        return;
      }
      lastStatus = state.status;
      lastUsers = state.users;
      lastChannels = state.channels;
      lastChannel = state.currentChannel;
      lastTalking = state.talkingSessions;
      lastOwnSession = state.ownSession;
      lastVoiceState = state.voiceState;
      pushUpdate();
    });
  }, [cfg.enabled, cfg.onlySpeaking, cfg.opacity, cfg.position]);
}
