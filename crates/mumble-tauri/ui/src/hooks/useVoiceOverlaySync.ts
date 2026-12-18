/**
 * Synchronizes the desktop in-game voice overlay window (`voice-overlay`)
 * with user preferences, foreground visibility (auto-show when main window is
 * hidden/minimized/covered), and live channel/talking state from `useAppStore`.
 */
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../store";
import { getPreferences, updatePreferences } from "../preferencesStorage";
import { isDesktopPlatform } from "../utils/platform";
import type {
  UserPreferences,
  VoiceOverlayDockEdge,
  VoiceOverlayLayout,
  VoiceOverlayPosition,
  VoiceOverlayShowMode,
} from "../types";
import type { VoiceOverlayPayload } from "../pages/VoiceOverlayPage";

interface OverlayConfig {
  enabled: boolean;
  position: VoiceOverlayPosition;
  onlySpeaking: boolean;
  opacity: number;
  locked: boolean;
  customX: number | null;
  customY: number | null;
  showMode: VoiceOverlayShowMode;
  layout: VoiceOverlayLayout;
  dockEdge: VoiceOverlayDockEdge;
}

const DEFAULT_OVERLAY: OverlayConfig = {
  enabled: false,
  position: "left-center",
  onlySpeaking: false,
  opacity: 0.45,
  locked: true,
  customX: null,
  customY: null,
  showMode: "auto",
  layout: "vertical",
  dockEdge: "left",
};

function readOverlayConfig(prefs: Partial<UserPreferences>): OverlayConfig {
  return {
    enabled: prefs.voiceOverlayEnabled ?? false,
    position: prefs.voiceOverlayPosition ?? "left-center",
    onlySpeaking: prefs.voiceOverlayOnlySpeaking ?? false,
    opacity: prefs.voiceOverlayOpacity ?? 0.45,
    locked: prefs.voiceOverlayLocked ?? true,
    customX: prefs.voiceOverlayCustomX ?? null,
    customY: prefs.voiceOverlayCustomY ?? null,
    showMode: prefs.voiceOverlayShowMode ?? "auto",
    layout: prefs.voiceOverlayLayout ?? "vertical",
    dockEdge: prefs.voiceOverlayDockEdge ?? "left",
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
      locked: cfg.locked,
      layout: cfg.layout,
      dock_edge: cfg.dockEdge,
    };
  }
  const channel = s.channels.find((c) => c.id === s.currentChannel);
  const members = s.users
    .filter((u) => u.channel_id === s.currentChannel)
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
    })
    .sort((a, b) => {
      // Keep active speakers visible first so they are never clipped in compact/horizontal mode.
      if (a.talking !== b.talking) return a.talking ? -1 : 1;
      if (a.is_self !== b.is_self) return a.is_self ? -1 : 1;
      const aQuiet = a.muted || a.deafened;
      const bQuiet = b.muted || b.deafened;
      if (aQuiet !== bQuiet) return aQuiet ? 1 : -1;
      return a.name.localeCompare(b.name);
    })
    .slice(0, 24);

  return {
    channel_name: channel?.name ?? "",
    members,
    only_speaking: cfg.onlySpeaking,
    opacity: cfg.opacity,
    position: cfg.position,
    locked: cfg.locked,
    layout: cfg.layout,
    dock_edge: cfg.dockEdge,
  };
}

export function useVoiceOverlaySync(): void {
  const [cfg, setCfg] = useState<OverlayConfig>(DEFAULT_OVERLAY);
  const cfgRef = useRef<OverlayConfig>(DEFAULT_OVERLAY);
  cfgRef.current = cfg;

  const connected = useAppStore((s) => s.status === "connected");
  const [mainForeground, setMainForeground] = useState(true);
  const shouldShowRef = useRef(false);
  const wasEnabledRef = useRef(false);
  const lastBackendMoveRef = useRef<{
    x: number;
    y: number;
    layout?: VoiceOverlayLayout;
  } | null>(null);
  const lastBackendLockRef = useRef<boolean | null>(null);

  useEffect(() => {
    if (!isDesktopPlatform()) return;
    getPreferences()
      .then((prefs) => setCfg(readOverlayConfig(prefs)))
      .catch(() => {});

    invoke<boolean>("is_main_window_foreground")
      .then(setMainForeground)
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
          locked: detail.voiceOverlayLocked ?? prev.locked,
          customX:
            detail.voiceOverlayCustomX !== undefined
              ? detail.voiceOverlayCustomX
              : prev.customX,
          customY:
            detail.voiceOverlayCustomY !== undefined
              ? detail.voiceOverlayCustomY
              : prev.customY,
          showMode: detail.voiceOverlayShowMode ?? prev.showMode,
          layout: detail.voiceOverlayLayout ?? prev.layout,
          dockEdge: detail.voiceOverlayDockEdge ?? prev.dockEdge,
        };
        if (
          next.enabled === prev.enabled &&
          next.position === prev.position &&
          next.onlySpeaking === prev.onlySpeaking &&
          next.opacity === prev.opacity &&
          next.locked === prev.locked &&
          next.customX === prev.customX &&
          next.customY === prev.customY &&
          next.showMode === prev.showMode &&
          next.layout === prev.layout &&
          next.dockEdge === prev.dockEdge
        ) {
          return prev;
        }
        return next;
      });
    };

    let fgTimer: ReturnType<typeof setTimeout> | null = null;
    const unlistenForeground = listen<{ foreground: boolean }>(
      "main-window-foreground-changed",
      (ev) => {
        if (fgTimer !== null) {
          clearTimeout(fgTimer);
          fgTimer = null;
        }
        if (ev.payload.foreground) {
          setMainForeground(true);
        } else {
          // Small debounce avoids flashing overlay on transient menus/dialogs.
          fgTimer = setTimeout(() => {
            setMainForeground(false);
          }, 160);
        }
      },
    );

    const unlistenMoved = listen<{
      x: number;
      y: number;
      layout?: VoiceOverlayLayout;
      dock_edge?: VoiceOverlayDockEdge;
    }>("voice-overlay-moved", (ev) => {
      const patch: Partial<UserPreferences> = {
        voiceOverlayCustomX: ev.payload.x,
        voiceOverlayCustomY: ev.payload.y,
      };
      if (ev.payload.layout) patch.voiceOverlayLayout = ev.payload.layout;
      if (ev.payload.dock_edge) patch.voiceOverlayDockEdge = ev.payload.dock_edge;
      lastBackendMoveRef.current = {
        x: ev.payload.x,
        y: ev.payload.y,
        layout: ev.payload.layout,
      };
      void updatePreferences(patch);
    });

    const unlistenLockChanged = listen<{
      locked: boolean;
      x: number | null;
      y: number | null;
    }>("voice-overlay-lock-changed", (ev) => {
      const patch: Partial<UserPreferences> = {
        voiceOverlayLocked: ev.payload.locked,
      };
      if (ev.payload.locked && ev.payload.x !== null && ev.payload.y !== null) {
        patch.voiceOverlayCustomX = ev.payload.x;
        patch.voiceOverlayCustomY = ev.payload.y;
      }
      if (
        patch.voiceOverlayLocked === cfgRef.current.locked &&
        patch.voiceOverlayCustomX === undefined
      ) {
        return;
      }
      if (patch.voiceOverlayLocked !== cfgRef.current.locked) {
        lastBackendLockRef.current = ev.payload.locked;
      }
      if (ev.payload.x !== null && ev.payload.y !== null && ev.payload.locked) {
        lastBackendMoveRef.current = {
          x: ev.payload.x,
          y: ev.payload.y,
        };
      }
      void updatePreferences(patch);
    });

    window.addEventListener("preferences-changed", onPrefsChanged);
    return () => {
      if (fgTimer !== null) clearTimeout(fgTimer);
      window.removeEventListener("preferences-changed", onPrefsChanged);
      unlistenForeground.then((u) => u());
      unlistenMoved.then((u) => u());
      unlistenLockChanged.then((u) => u());
      invoke("close_voice_overlay").catch(() => {});
    };
  }, []);

  const shouldShow =
    cfg.enabled &&
    (!cfg.locked || (connected && (cfg.showMode === "always" || !mainForeground)));
  shouldShowRef.current = shouldShow;

  useEffect(() => {
    if (!isDesktopPlatform()) return;
    if (!cfg.enabled) {
      wasEnabledRef.current = false;
      lastBackendMoveRef.current = null;
      invoke("close_voice_overlay").catch(() => {});
      return;
    }

    const syncedMove = lastBackendMoveRef.current;
    lastBackendMoveRef.current = null;
    if (
      wasEnabledRef.current &&
      syncedMove &&
      cfg.customX === syncedMove.x &&
      cfg.customY === syncedMove.y &&
      (!syncedMove.layout || cfg.layout === syncedMove.layout)
    ) {
      return;
    }
    wasEnabledRef.current = true;

    invoke("open_voice_overlay", {
      position: cfg.position,
      customX: cfg.customX,
      customY: cfg.customY,
      locked: cfg.locked,
      layout: cfg.layout,
      visible: shouldShowRef.current,
    })
      .then(() =>
        invoke("update_voice_overlay", { payload: buildPayload(cfgRef.current) }),
      )
      .catch(() => {});
  }, [cfg.enabled, cfg.position, cfg.customX, cfg.customY, cfg.layout]);

  useEffect(() => {
    if (!isDesktopPlatform() || !cfg.enabled) return;
    invoke("set_voice_overlay_visible", {
      visible: shouldShow,
      locked: cfg.locked,
    }).catch(() => {});
  }, [cfg.enabled, shouldShow, cfg.locked]);

  useEffect(() => {
    if (!isDesktopPlatform() || !cfg.enabled) return;
    if (lastBackendLockRef.current === cfg.locked) {
      lastBackendLockRef.current = null;
      return;
    }
    lastBackendLockRef.current = null;
    invoke("set_voice_overlay_locked", { locked: cfg.locked }).catch(() => {});
  }, [cfg.enabled, cfg.locked]);

  useEffect(() => {
    if (!isDesktopPlatform() || !cfg.enabled) return;

    let lastPayloadJson = "";
    let pendingTimer: ReturnType<typeof setTimeout> | null = null;
    let lastPushedAt = 0;

    const flushUpdate = () => {
      if (pendingTimer !== null) {
        clearTimeout(pendingTimer);
        pendingTimer = null;
      }
      const payload = buildPayload(cfgRef.current);
      const serialized = JSON.stringify(payload);
      if (serialized === lastPayloadJson) return;
      lastPayloadJson = serialized;
      lastPushedAt = Date.now();
      invoke("update_voice_overlay", { payload }).catch(() => {});
    };

    const scheduleUpdate = () => {
      const elapsed = Date.now() - lastPushedAt;
      if (elapsed >= 50) {
        flushUpdate();
      } else if (pendingTimer === null) {
        pendingTimer = setTimeout(flushUpdate, 50 - elapsed);
      }
    };

    flushUpdate();

    let lastStatus = useAppStore.getState().status;
    let lastUsers = useAppStore.getState().users;
    let lastChannels = useAppStore.getState().channels;
    let lastChannel = useAppStore.getState().currentChannel;
    let lastTalking = useAppStore.getState().talkingSessions;
    let lastOwnSession = useAppStore.getState().ownSession;
    let lastVoiceState = useAppStore.getState().voiceState;

    const unsubscribe = useAppStore.subscribe((state) => {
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
      scheduleUpdate();
    });

    return () => {
      if (pendingTimer !== null) clearTimeout(pendingTimer);
      unsubscribe();
    };
  }, [cfg.enabled, cfg.onlySpeaking, cfg.opacity, cfg.position, cfg.locked, cfg.layout, cfg.dockEdge]);
}
