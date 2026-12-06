import { describe, it, expect, vi, beforeEach } from "vitest";

const invokeMock = vi.fn().mockResolvedValue(undefined);
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

let storeMap: Record<string, unknown> = {};
vi.mock("@tauri-apps/plugin-store", () => ({
  load: vi.fn().mockImplementation(() =>
    Promise.resolve({
      get: vi.fn().mockImplementation((k: string) => Promise.resolve(storeMap[k] ?? null)),
      set: vi.fn().mockImplementation((k: string, v: unknown) => {
        storeMap[k] = v;
        return Promise.resolve();
      }),
      delete: vi.fn().mockImplementation((k: string) => {
        delete storeMap[k];
        return Promise.resolve();
      }),
    }),
  ),
}));

import { resolveAvatarBorder, getProfileDecorationPreview } from "../../utils/avatarBorder";
import { persistAndSyncProfile } from "../../pages/settings/profileSync";
import { loadProfileData } from "../../pages/settings/profileData";
import {
  pushMobileBackHandler,
  dispatchMobileBack,
  installGlobalMobileBackBridge,
} from "../../utils/mobileBack";

describe("avatarBorder helpers", () => {
  it("resolves preset, rainbow, and compact borders", () => {
    const gold = resolveAvatarBorder({ avatarBorder: "gold" });
    expect(gold.border).toContain("#d4a017");

    const compactGold = resolveAvatarBorder({ avatarBorder: "gold" }, { compact: true });
    expect(compactGold.border).toBe("2px solid #d4a017");

    const rainbow = resolveAvatarBorder({ avatarBorder: "rainbow" });
    expect(rainbow.backgroundImage).toContain("conic-gradient");

    expect(resolveAvatarBorder({ avatarBorder: "default" }, { compact: true })).toEqual({});
    expect(getProfileDecorationPreview({ decoration: "sparkle" })).toBe("✨");
    expect(getProfileDecorationPreview({ decoration: "none" })).toBeNull();
  });
});

describe("persistAndSyncProfile", () => {
  beforeEach(() => {
    storeMap = {};
    invokeMock.mockClear();
  });

  it("syncs to server and clears pendingServerSync for matching null (no-cert) identity", async () => {
    const status = await persistAndSyncProfile({
      profile: { avatarBorder: "neon_blue", decoration: "sparkle" },
      bio: "hi",
      avatarDataUrl: null,
      identityLabel: null,
      shouldSyncToServer: true,
      ownSession: 7,
    });

    expect(status).toBe("synced");
    expect(invokeMock).toHaveBeenCalledWith("set_user_comment", {
      comment: expect.stringContaining('"avatarBorder":"neon_blue"'),
    });
    expect(invokeMock).toHaveBeenCalledWith("set_user_texture", { texture: [] });

    const saved = await loadProfileData(null);
    expect(saved.profile.avatarBorder).toBe("neon_blue");
    expect(saved.pendingServerSync).toBe(false);
  });

  it("marks pendingServerSync when saved offline", async () => {
    const status = await persistAndSyncProfile({
      profile: { avatarBorder: "gold" },
      bio: "",
      avatarDataUrl: null,
      identityLabel: "work",
      shouldSyncToServer: false,
      ownSession: null,
    });

    expect(status).toBe("savedLocal");
    expect(invokeMock).not.toHaveBeenCalled();

    const saved = await loadProfileData("work");
    expect(saved.profile.avatarBorder).toBe("gold");
    expect(saved.pendingServerSync).toBe(true);
  });
});

describe("mobileBack stack", () => {
  it("dispatches topmost handler first and falls back cleanly", () => {
    const calls: string[] = [];
    const unreg1 = pushMobileBackHandler(() => {
      calls.push("drawer");
      return true;
    });
    const unreg2 = pushMobileBackHandler(() => {
      calls.push("sheet");
      return true;
    });

    const uninstall = installGlobalMobileBackBridge(() => {
      calls.push("fallback");
      return true;
    });

    const win = globalThis as unknown as { __fancyHandleBack?: () => boolean };
    expect(win.__fancyHandleBack?.()).toBe(true);
    expect(calls).toEqual(["sheet"]);

    unreg2();
    expect(dispatchMobileBack()).toBe(true);
    expect(calls).toEqual(["sheet", "drawer"]);

    unreg1();
    expect(win.__fancyHandleBack?.()).toBe(true);
    expect(calls).toEqual(["sheet", "drawer", "fallback"]);
    uninstall();
  });
});
