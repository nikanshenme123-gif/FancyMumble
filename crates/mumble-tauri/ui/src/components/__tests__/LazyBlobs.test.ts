/**
 * Regression tests for the lazy avatar / channel-description cache.
 *
 * Covers the contract that keeps the IPC payload small:
 *  - cached avatars are reused while `texture_size` matches
 *  - a changed `texture_size` triggers a re-fetch
 *  - empty / null sizes never invoke
 *  - `setUserAvatarBytes` populates the cache synchronously
 *  - in-flight requests for the same key are deduplicated
 */

import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(args[0] as string, args[1]),
}));

import {
  getCachedUserAvatar,
  getCachedChannelDescription,
  prefetchUserAvatar,
  prefetchChannelDescription,
  setUserAvatarBytes,
  trimLazyBlobCaches,
  notifyLazyBlobsRestored,
  useUserAvatars,
  _clearLazyBlobsForTests,
} from "../../lazyBlobs";

// jsdom does not implement object URLs; avatars are blob object URLs now.
let objectUrlCounter = 0;
beforeEach(() => {
  invokeMock.mockReset();
  objectUrlCounter = 0;
  globalThis.URL.createObjectURL = vi.fn(() => `blob:test/${++objectUrlCounter}`);
  globalThis.URL.revokeObjectURL = vi.fn();
  _clearLazyBlobsForTests();
});

describe("lazyBlobs avatar cache", () => {
  it("returns null for unknown sessions", () => {
    expect(getCachedUserAvatar(1, 100)).toBeNull();
  });

  it("returns null when textureSize is null or zero (no fetch needed)", () => {
    expect(getCachedUserAvatar(1, null)).toBeNull();
    expect(getCachedUserAvatar(1, 0)).toBeNull();
  });

  it("setUserAvatarBytes populates the cache synchronously", () => {
    setUserAvatarBytes(42, [1, 2, 3, 4]);
    const url = getCachedUserAvatar(42, 4);
    expect(url).not.toBeNull();
    expect(url!.startsWith("blob:")).toBe(true);
  });

  it("returns null when the cached size does not match (stale -> refetch)", () => {
    setUserAvatarBytes(42, [1, 2, 3, 4]);
    expect(getCachedUserAvatar(42, 4)).not.toBeNull();
    expect(getCachedUserAvatar(42, 99)).toBeNull();
  });

  it("setUserAvatarBytes ignores empty bytes", () => {
    setUserAvatarBytes(7, null);
    setUserAvatarBytes(7, []);
    expect(getCachedUserAvatar(7, 0)).toBeNull();
  });

  it("prefetchUserAvatar invokes get_user_texture exactly once", async () => {
    invokeMock.mockResolvedValueOnce([10, 20, 30]);
    prefetchUserAvatar(5, 3);
    prefetchUserAvatar(5, 3); // dedup while in-flight
    await Promise.resolve();
    await Promise.resolve();
    const calls = invokeMock.mock.calls.filter((c) => c[0] === "get_user_texture");
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toEqual({ session: 5 });
  });

  it("prefetchUserAvatar does not invoke when already cached", async () => {
    setUserAvatarBytes(9, [1, 2]);
    prefetchUserAvatar(9, 2);
    await Promise.resolve();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("prefetchUserAvatar does not invoke for null/zero sizes", () => {
    prefetchUserAvatar(1, null);
    prefetchUserAvatar(1, 0);
    expect(invokeMock).not.toHaveBeenCalled();
  });
});

describe("lazyBlobs channel description cache", () => {
  it("returns null for unknown channels", () => {
    expect(getCachedChannelDescription(1, 50)).toBeNull();
  });

  it("returns null when descriptionSize is null or zero", () => {
    expect(getCachedChannelDescription(1, null)).toBeNull();
    expect(getCachedChannelDescription(1, 0)).toBeNull();
  });

  it("prefetchChannelDescription invokes get_channel_description and caches the text", async () => {
    invokeMock.mockResolvedValueOnce("hello world");
    prefetchChannelDescription(11, 11);
    await Promise.resolve();
    await Promise.resolve();
    const calls = invokeMock.mock.calls.filter((c) => c[0] === "get_channel_description");
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toEqual({ channelId: 11 });
    expect(getCachedChannelDescription(11, 11)).toBe("hello world");
  });

  it("does not re-invoke when description already cached", async () => {
    invokeMock.mockResolvedValueOnce("cached body");
    prefetchChannelDescription(20, 11);
    await Promise.resolve();
    await Promise.resolve();
    invokeMock.mockClear();

    prefetchChannelDescription(20, 11);
    await Promise.resolve();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("re-fetches when descriptionSize changes", async () => {
    invokeMock.mockResolvedValueOnce("first").mockResolvedValueOnce("second");
    prefetchChannelDescription(30, 5);
    await Promise.resolve();
    await Promise.resolve();
    expect(getCachedChannelDescription(30, 5)).toBe("first");

    prefetchChannelDescription(30, 6);
    await Promise.resolve();
    await Promise.resolve();
    expect(getCachedChannelDescription(30, 5)).toBeNull();
    expect(getCachedChannelDescription(30, 6)).toBe("second");
  });

  it("trimLazyBlobCaches revokes cached avatar object URLs and clears caches", async () => {
    setUserAvatarBytes(77, [1, 2, 3, 4]);
    invokeMock.mockResolvedValueOnce("cached desc");
    prefetchChannelDescription(88, 11);
    await Promise.resolve();
    await Promise.resolve();

    const avatarUrl = getCachedUserAvatar(77, 4);
    expect(avatarUrl).not.toBeNull();
    expect(getCachedChannelDescription(88, 11)).toBe("cached desc");

    trimLazyBlobCaches();

    expect(globalThis.URL.revokeObjectURL).toHaveBeenCalledWith(avatarUrl);
    expect(getCachedUserAvatar(77, 4)).toBeNull();
    expect(getCachedChannelDescription(88, 11)).toBeNull();
  });

  it("useUserAvatars drops revoked blob URLs and refetches on restore", async () => {
    setUserAvatarBytes(77, [1, 2, 3, 4]);
    const initialUrl = getCachedUserAvatar(77, 4);
    expect(initialUrl).toBe("blob:test/1");

    const users = [{ session: 77, texture_size: 4 }];
    const { result } = renderHook(() => useUserAvatars(users));
    expect(result.current.get(77)).toBe("blob:test/1");

    let resolveFetch!: (bytes: number[]) => void;
    invokeMock.mockImplementationOnce(
      () =>
        new Promise<number[]>((resolve) => {
          resolveFetch = resolve;
        }),
    );

    act(() => {
      trimLazyBlobCaches();
      notifyLazyBlobsRestored();
    });

    // Revoked URL must not linger in the returned map while re-fetching.
    expect(result.current.has(77)).toBe(false);

    await act(async () => {
      resolveFetch([5, 6, 7, 8]);
    });

    await waitFor(() => {
      expect(result.current.get(77)).toBe("blob:test/2");
    });
  });
});
