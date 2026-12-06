import {
  register,
  unregister,
  isRegistered,
} from "@tauri-apps/plugin-global-shortcut";
import { invoke } from "@tauri-apps/api/core";
import { load } from "../../utils/store";

export interface ShortcutBindings {
  // Voice - global
  pushToTalk: string;
  toggleMute: string;
  toggleDeafen: string;
  voicePriority: string;
  // Voice - in-app
  toggleActivationMode: string;
  // Channel navigation - in-app
  moveChannelUp: string;
  moveChannelDown: string;
  jumpToRootChannel: string;
  toggleChannelSidebar: string;
  toggleMemberPanel: string;
  openQuickSearch: string;
  openQuickSwitcher: string;
  // Window - in-app
  openSettings: string;
  toggleFullscreen: string;
  toggleDevOverlay: string;
}

export const DEFAULT_SHORTCUTS: ShortcutBindings = {
  pushToTalk: "",
  toggleMute: "Ctrl+Shift+M",
  toggleDeafen: "Ctrl+Shift+D",
  voicePriority: "",
  toggleActivationMode: "",
  moveChannelUp: "Alt+ArrowUp",
  moveChannelDown: "Alt+ArrowDown",
  jumpToRootChannel: "Alt+Home",
  toggleChannelSidebar: "Ctrl+B",
  toggleMemberPanel: "Ctrl+U",
  openQuickSearch: "Ctrl+F",
  openQuickSwitcher: "Ctrl+Shift+F",
  openSettings: "Ctrl+,",
  toggleFullscreen: "F11",
  toggleDevOverlay: "Ctrl+Shift+I",
};

/** Shortcut keys that require OS-level global registration. */
const GLOBAL_SHORTCUT_COMMANDS: Partial<Record<keyof ShortcutBindings, string>> = {
  toggleMute: "toggle_mute",
  toggleDeafen: "toggle_deafen",
};

/** Shortcut keys that use press-and-release (PTT-style) global registration. */
const PTT_SHORTCUT_COMMANDS: Partial<Record<keyof ShortcutBindings, { start: string; end: string }>> = {
  pushToTalk: { start: "push_to_talk_start", end: "push_to_talk_end" },
  voicePriority: { start: "voice_priority_start", end: "voice_priority_end" },
};

const SHORTCUT_STORE = "shortcuts.json";

export async function loadShortcuts(): Promise<ShortcutBindings> {
  const store = await load(SHORTCUT_STORE, { autoSave: true, defaults: {} });
  const saved = await store.get<Partial<ShortcutBindings>>("shortcuts");
  return { ...DEFAULT_SHORTCUTS, ...saved };
}

export async function saveShortcuts(shortcuts: ShortcutBindings): Promise<void> {
  const store = await load(SHORTCUT_STORE, { autoSave: true, defaults: {} });
  await store.set("shortcuts", shortcuts);
}

export function eventToShortcut(e: React.KeyboardEvent): string | null {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  const key = e.key;
  if (["Control", "Alt", "Shift", "Meta"].includes(key)) return null;
  parts.push(key.length === 1 ? key.toUpperCase() : key);
  return parts.join("+");
}

export interface ShortcutRegistrationStatus {
  ok: boolean;
  error?: string;
}

export async function applyGlobalShortcut(
  shortcut: string,
  command: string,
): Promise<ShortcutRegistrationStatus> {
  if (!shortcut) return { ok: true };
  try {
    if (await isRegistered(shortcut)) await unregister(shortcut);
    await register(shortcut, (event) => {
      if (event.state === "Pressed") {
        invoke(command).catch(console.error);
      }
    });
    return { ok: true };
  } catch (e) {
    console.warn(`Failed to register shortcut "${shortcut}":`, e);
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

export async function applyPttShortcut(
  shortcut: string,
  startCommand: string,
  endCommand: string,
): Promise<ShortcutRegistrationStatus> {
  if (!shortcut) return { ok: true };
  try {
    if (await isRegistered(shortcut)) await unregister(shortcut);
    await register(shortcut, (event) => {
      if (event.state === "Pressed") {
        invoke(startCommand).catch(console.error);
      } else if (event.state === "Released") {
        invoke(endCommand).catch(console.error);
      }
    });
    return { ok: true };
  } catch (e) {
    console.warn(`Failed to register PTT shortcut "${shortcut}":`, e);
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

export async function clearGlobalShortcut(shortcut: string): Promise<void> {
  if (!shortcut) return;
  try {
    if (await isRegistered(shortcut)) await unregister(shortcut);
  } catch {
    /* ignore */
  }
}

let lastGlobalShortcutErrors: Partial<Record<keyof ShortcutBindings, string>> = {};

export function getLastGlobalShortcutErrors(): Partial<Record<keyof ShortcutBindings, string>> {
  return { ...lastGlobalShortcutErrors };
}

/** Apply (or clear) all global shortcuts from a bindings object. */
export async function applyAllGlobalShortcuts(
  bindings: ShortcutBindings,
): Promise<Partial<Record<keyof ShortcutBindings, string>>> {
  const errors: Partial<Record<keyof ShortcutBindings, string>> = {};
  for (const [key, cmd] of Object.entries(GLOBAL_SHORTCUT_COMMANDS)) {
    const k = key as keyof ShortcutBindings;
    const shortcut = bindings[k];
    if (shortcut) {
      const res = await applyGlobalShortcut(shortcut, cmd);
      if (!res.ok && res.error) errors[k] = res.error;
    }
  }
  for (const [key, cmds] of Object.entries(PTT_SHORTCUT_COMMANDS)) {
    const k = key as keyof ShortcutBindings;
    const shortcut = bindings[k];
    if (shortcut) {
      const res = await applyPttShortcut(shortcut, cmds.start, cmds.end);
      if (!res.ok && res.error) errors[k] = res.error;
    }
  }
  lastGlobalShortcutErrors = errors;
  return errors;
}

function isGlobalShortcutKey(key: keyof ShortcutBindings): boolean {
  return key in GLOBAL_SHORTCUT_COMMANDS || key in PTT_SHORTCUT_COMMANDS;
}

async function registerGlobalAction(
  key: keyof ShortcutBindings,
  shortcut: string,
): Promise<ShortcutRegistrationStatus> {
  let res: ShortcutRegistrationStatus = { ok: true };
  const toggleCmd = GLOBAL_SHORTCUT_COMMANDS[key];
  if (toggleCmd) {
    res = await applyGlobalShortcut(shortcut, toggleCmd);
  } else {
    const pttCmds = PTT_SHORTCUT_COMMANDS[key];
    if (pttCmds) {
      res = await applyPttShortcut(shortcut, pttCmds.start, pttCmds.end);
    }
  }
  if (isGlobalShortcutKey(key)) {
    if (res.ok) {
      delete lastGlobalShortcutErrors[key];
    } else {
      lastGlobalShortcutErrors[key] = res.error ?? "Failed to register shortcut";
    }
  }
  return res;
}

/** Determine how to (re)register a shortcut when the user changes it. */
export async function applyChangedShortcut(
  key: keyof ShortcutBindings,
  prev: string,
  next: string,
  allBindings?: ShortcutBindings,
): Promise<ShortcutRegistrationStatus> {
  const prevNorm = prev.trim().toLowerCase();
  const survivingMatches =
    prevNorm && allBindings
      ? (
          Object.keys({
            ...GLOBAL_SHORTCUT_COMMANDS,
            ...PTT_SHORTCUT_COMMANDS,
          }) as Array<keyof ShortcutBindings>
        ).filter(
          (otherKey) =>
            otherKey !== key &&
            allBindings[otherKey]?.trim().toLowerCase() === prevNorm,
        )
      : [];

  if (prev && survivingMatches.length === 0) {
    await clearGlobalShortcut(prev);
  }

  const res = await registerGlobalAction(key, next);

  // If `prev` was shared with another global action (whose OS listener may
  // have been overwritten when `key` took the combo), re-register the surviving
  // action so the OS hotkey belongs to it again.
  if (next.trim().toLowerCase() !== prevNorm) {
    for (const survivor of survivingMatches) {
      const survivorShortcut = allBindings?.[survivor];
      if (survivorShortcut) {
        await registerGlobalAction(survivor, survivorShortcut);
      }
    }
  }

  return res;
}

/** Detect shortcuts bound to the exact same key combination across actions. */
export function findDuplicateShortcuts(
  bindings: ShortcutBindings,
): Partial<Record<keyof ShortcutBindings, Array<keyof ShortcutBindings>>> {
  const byCombo = new Map<string, Array<keyof ShortcutBindings>>();
  for (const [k, combo] of Object.entries(bindings)) {
    const norm = combo.trim().toLowerCase();
    if (!norm) continue;
    const list = byCombo.get(norm) ?? [];
    list.push(k as keyof ShortcutBindings);
    byCombo.set(norm, list);
  }
  const duplicates: Partial<Record<keyof ShortcutBindings, Array<keyof ShortcutBindings>>> = {};
  for (const keys of byCombo.values()) {
    if (keys.length < 2) continue;
    for (const k of keys) {
      duplicates[k] = keys.filter((other) => other !== k);
    }
  }
  return duplicates;
}

/** Clear all current global shortcuts, restore defaults, and re-register. */
export async function resetShortcutsToDefaults(
  current: ShortcutBindings,
): Promise<{
  bindings: ShortcutBindings;
  errors: Partial<Record<keyof ShortcutBindings, string>>;
}> {
  for (const key of [
    ...Object.keys(GLOBAL_SHORTCUT_COMMANDS),
    ...Object.keys(PTT_SHORTCUT_COMMANDS),
  ] as Array<keyof ShortcutBindings>) {
    await clearGlobalShortcut(current[key]);
  }
  const bindings = { ...DEFAULT_SHORTCUTS };
  await saveShortcuts(bindings);
  const errors = await applyAllGlobalShortcuts(bindings);
  return { bindings, errors };
}
