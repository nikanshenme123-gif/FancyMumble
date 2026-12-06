import { describe, it, expect, vi, beforeEach } from "vitest";
import type { SavedServer, AudioSettings } from "../../types";

const invokeMock = vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>();
const registerMock = vi.fn();
const unregisterMock = vi.fn();
const isRegisteredMock = vi.fn();

const storeData: Record<string, Record<string, unknown>> = {};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(args[0] as string, args[1]),
}));

vi.mock("@tauri-apps/plugin-global-shortcut", () => ({
  register: (...args: unknown[]) => registerMock(...args),
  unregister: (...args: unknown[]) => unregisterMock(...args),
  isRegistered: (...args: unknown[]) => isRegisteredMock(...args),
}));

vi.mock("../../utils/store", () => ({
  load: vi.fn(async (file: string) => {
    storeData[file] ??= {};
    return {
      get: vi.fn(async (key: string) => storeData[file][key]),
      set: vi.fn(async (key: string, val: unknown) => {
        storeData[file][key] = val;
      }),
      save: vi.fn(async () => undefined),
      clear: vi.fn(async () => {
        storeData[file] = {};
      }),
    };
  }),
}));

import {
  DEFAULT_SHORTCUTS,
  findDuplicateShortcuts,
  applyAllGlobalShortcuts,
  applyChangedShortcut,
  resetShortcutsToDefaults,
} from "../../pages/settings/shortcutHelpers";
import {
  getActivationMode,
  getNextActivationMode,
  patchForActivationMode,
  applyActivationMode,
} from "../../utils/audioActivation";
import { getSavedServers, updateServer } from "../../serverStorage";

describe("Feature enhancements verification", () => {
  beforeEach(() => {
    invokeMock.mockReset().mockResolvedValue(undefined);
    registerMock.mockReset().mockResolvedValue(undefined);
    unregisterMock.mockReset().mockResolvedValue(undefined);
    isRegisteredMock.mockReset().mockResolvedValue(false);
    for (const k of Object.keys(storeData)) {
      delete storeData[k];
    }
  });

  it("detects duplicate shortcut bindings case-insensitively", () => {
    const dups = findDuplicateShortcuts({
      ...DEFAULT_SHORTCUTS,
      pushToTalk: "ctrl+shift+m",
    });
    expect(dups.pushToTalk).toEqual(["toggleMute"]);
    expect(dups.toggleMute).toEqual(["pushToTalk"]);
  });

  it("surfaces global shortcut registration failures and resets defaults", async () => {
    registerMock.mockImplementation(async (shortcut: string) => {
      if (shortcut === "Ctrl+Shift+M") {
        throw new Error("HotKey already registered");
      }
    });

    const errors = await applyAllGlobalShortcuts({
      ...DEFAULT_SHORTCUTS,
      toggleMute: "Ctrl+Shift+M",
    });
    expect(errors.toggleMute).toContain("HotKey already registered");

    registerMock.mockResolvedValue(undefined);
    const resetResult = await resetShortcutsToDefaults({
      ...DEFAULT_SHORTCUTS,
      toggleMute: "Ctrl+Alt+Z",
      openSettings: "Ctrl+Alt+S",
    });
    expect(resetResult.bindings).toEqual(DEFAULT_SHORTCUTS);
    expect(resetResult.errors).toEqual({});
  });

  it("re-registers surviving global shortcut when clearing a duplicate", async () => {
    const bindings = {
      ...DEFAULT_SHORTCUTS,
      toggleMute: "Ctrl+Shift+M",
      toggleDeafen: "",
    };

    await applyChangedShortcut("toggleDeafen", "Ctrl+Shift+M", "", bindings);

    expect(unregisterMock).not.toHaveBeenCalledWith("Ctrl+Shift+M");
    expect(registerMock).toHaveBeenCalledWith("Ctrl+Shift+M", expect.any(Function));
    const registeredCb = registerMock.mock.calls.find((c) => c[0] === "Ctrl+Shift+M")?.[1];
    expect(registeredCb).toBeTypeOf("function");
    registeredCb?.({ state: "Pressed" });
    expect(invokeMock).toHaveBeenCalledWith("toggle_mute", undefined);
  });

  it("cycles audio activation modes and persists settings", async () => {
    const base: AudioSettings = {
      selected_device: null,
      auto_gain: true,
      vad_threshold: 0.01,
      max_gain_db: 15,
      noise_gate_close_ratio: 0.8,
      hold_frames: 15,
      push_to_talk: false,
      push_to_talk_key: null,
      bitrate_bps: 72000,
      frame_size_ms: 20,
      noise_suppression: true,
      denoiser_algorithm: "deepfilternet",
      denoiser_params: {},
      selected_output_device: null,
      input_volume: 1,
      output_volume: 1,
      auto_input_sensitivity: false,
      force_tcp_audio: false,
    };

    expect(getActivationMode(base)).toBe("voice");
    expect(getNextActivationMode("voice")).toBe("continuous");
    expect(getNextActivationMode("continuous")).toBe("ptt");
    expect(getNextActivationMode("ptt")).toBe("voice");
    expect(patchForActivationMode("ptt")).toEqual({
      push_to_talk: true,
      noise_suppression: false,
      auto_input_sensitivity: false,
    });

    invokeMock.mockResolvedValueOnce(base);
    const updated = await applyActivationMode("ptt");
    expect(updated.push_to_talk).toBe(true);
    expect(invokeMock).toHaveBeenCalledWith("set_audio_settings", {
      settings: expect.objectContaining({ push_to_talk: true, noise_suppression: false }),
    });
  });

  it("keeps at most one server marked autoConnect when updating servers", async () => {
    const initial: SavedServer[] = [
      { id: "s1", label: "One", host: "one.example", port: 64738, username: "a", cert_label: null, autoConnect: true },
      { id: "s2", label: "Two", host: "two.example", port: 64738, username: "b", cert_label: null, autoConnect: false },
    ];
    storeData["servers.json"] = { servers: initial };

    await updateServer("s2", { autoConnect: true });
    const list = await getSavedServers();
    expect(list.find((s) => s.id === "s1")?.autoConnect).toBe(false);
    expect(list.find((s) => s.id === "s2")?.autoConnect).toBe(true);
  });
});
