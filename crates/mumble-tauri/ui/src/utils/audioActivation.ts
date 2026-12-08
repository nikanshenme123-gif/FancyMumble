import { invoke } from "@tauri-apps/api/core";
import { saveAudioSettings } from "../preferencesStorage";
import type { AudioSettings } from "../types";

export type ActivationMode = "voice" | "continuous" | "ptt";

export const AUDIO_SETTINGS_CHANGED_EVENT = "audio-settings-changed";

export function notifyAudioSettingsChanged(next: AudioSettings): void {
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(AUDIO_SETTINGS_CHANGED_EVENT, { detail: next }));
  }
}

export function getActivationMode(
  settings: Pick<AudioSettings, "push_to_talk" | "noise_suppression">,
): ActivationMode {
  if (settings.push_to_talk) return "ptt";
  return settings.noise_suppression ? "voice" : "continuous";
}

export function getNextActivationMode(mode: ActivationMode): ActivationMode {
  if (mode === "voice") return "continuous";
  if (mode === "continuous") return "ptt";
  return "voice";
}

export function patchForActivationMode(mode: ActivationMode): Partial<AudioSettings> {
  switch (mode) {
    case "voice":
      return { push_to_talk: false, noise_suppression: true };
    case "continuous":
      return { push_to_talk: false, noise_suppression: false, auto_input_sensitivity: false };
    case "ptt":
      return { push_to_talk: true, noise_suppression: false, auto_input_sensitivity: false };
  }
}

export async function applyActivationMode(mode: ActivationMode): Promise<AudioSettings> {
  const current = await invoke<AudioSettings>("get_audio_settings");
  const next: AudioSettings = { ...current, ...patchForActivationMode(mode) };
  await invoke("set_audio_settings", { settings: next });
  await saveAudioSettings(next);
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(AUDIO_SETTINGS_CHANGED_EVENT, { detail: next }));
  }
  return next;
}

export async function cycleActivationMode(): Promise<ActivationMode> {
  const current = await invoke<AudioSettings>("get_audio_settings");
  const nextMode = getNextActivationMode(getActivationMode(current));
  await applyActivationMode(nextMode);
  return nextMode;
}
