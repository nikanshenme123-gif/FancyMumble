import { beforeEach, describe, expect, it, vi } from "vitest";

let storeData: Record<string, unknown> = {};
let saveCount = 0;

vi.mock("@tauri-apps/plugin-store", () => ({
  load: vi.fn().mockImplementation(() =>
    Promise.resolve({
      get: vi.fn().mockImplementation(async (key: string) => {
        await Promise.resolve();
        return storeData[key] ?? null;
      }),
      set: vi.fn().mockImplementation(async (key: string, value: unknown) => {
        await Promise.resolve();
        storeData[key] = value;
      }),
      save: vi.fn().mockImplementation(async () => {
        await Promise.resolve();
        saveCount += 1;
      }),
    }),
  ),
}));

import { getUserVolumes, saveUserVolume } from "../../preferencesStorage";
import {
  getUserVolumeCandidateKeys,
  getUserVolumeKey,
  lookupUserVolume,
  resolveActiveServerKey,
} from "../../utils/userVolume";

describe("userVolume helpers", () => {
  it("prefers certificate hash when available", () => {
    const key = getUserVolumeKey(
      { hash: "abc123", user_id: 42, name: "Alice" },
      "mumble.example:64738",
    );
    expect(key).toBe("abc123");
  });

  it("falls back to server-scoped user_id and normalized name without cert hash", () => {
    expect(
      getUserVolumeKey({ user_id: 7, name: "Bob" }, "s1.example:64738"),
    ).toBe("uid:s1.example:64738:7");

    expect(
      getUserVolumeKey({ user_id: null, name: "  Alice  " }, "s1.example:64738"),
    ).toBe("name:s1.example:64738:alice");
  });

  it("looks up stored volume across priority candidate keys", () => {
    const map: Record<string, number> = {
      "name:s1.example:64738:charlie": 55,
      deadbeef: 140,
    };

    expect(
      lookupUserVolume(map, { name: "Charlie" }, "s1.example:64738"),
    ).toBe(55);
    expect(
      lookupUserVolume(
        map,
        { hash: "deadbeef", name: "Charlie" },
        "s1.example:64738",
      ),
    ).toBe(140);
    expect(
      lookupUserVolume(map, { name: "Charlie" }, "other.example:64738"),
    ).toBe(100);
  });

  it("resolves active server key from sessions or pendingConnect", () => {
    expect(
      resolveActiveServerKey({
        activeServerId: "srv-1",
        sessions: [{ id: "srv-1", host: "voice.test", port: 64738 }],
        pendingConnect: { host: "old.test", port: 64738 },
      }),
    ).toBe("voice.test:64738");

    expect(
      resolveActiveServerKey({
        activeServerId: null,
        sessions: [],
        pendingConnect: { host: "pending.test", port: 64738 },
      }),
    ).toBe("pending.test:64738");
  });

  it("lists candidate keys in priority order", () => {
    expect(
      getUserVolumeCandidateKeys(
        { hash: "h1", user_id: 9, name: "Dana" },
        "srv:64738",
      ),
    ).toEqual([
      "h1",
      "uid:srv:64738:9",
      "uid:9",
      "name:srv:64738:dana",
      "name:dana",
    ]);
  });
});

describe("saveUserVolume & getUserVolumes serialization", () => {
  beforeEach(() => {
    storeData = {};
    saveCount = 0;
  });

  it("serializes concurrent writes without losing earlier updates", async () => {
    await Promise.all([
      saveUserVolume("user-a", 60),
      saveUserVolume("user-b", 150),
      saveUserVolume("user-a", 75),
    ]);

    const stored = await getUserVolumes();
    expect(stored).toEqual({
      "user-a": 75,
      "user-b": 150,
    });
    expect(saveCount).toBe(3);
  });

  it("cleans up fallback alias keys when resetting volume to 100", async () => {
    await saveUserVolume("name:srv:64738:bob", 40);
    await saveUserVolume("bobhash", 100, ["bobhash", "name:srv:64738:bob"]);

    const stored = await getUserVolumes();
    expect(stored).toEqual({});
  });
});
