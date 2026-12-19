import { describe, expect, it } from "vitest";
import { isForceUpdateRequired, parseSemver } from "../versionCheck";

describe("versionCheck", () => {
  it("parses valid SemVer strings with optional v prefix and prerelease suffix", () => {
    expect(parseSemver("0.6.2")).toEqual([0, 6, 2]);
    expect(parseSemver("v1.2.3-rc.1")).toEqual([1, 2, 3]);
    expect(parseSemver("invalid")).toBeNull();
  });

  it("forces update when behind by 2+ patch versions", () => {
    expect(isForceUpdateRequired("0.6.1", "0.6.2")).toBe(false);
    expect(isForceUpdateRequired("0.6.0", "0.6.2")).toBe(true);
    expect(isForceUpdateRequired("0.6.0", "0.6.3")).toBe(true);
  });

  it("forces update when behind by 1+ minor or major version", () => {
    expect(isForceUpdateRequired("0.5.9", "0.6.0")).toBe(true);
    expect(isForceUpdateRequired("0.6.2", "1.0.0")).toBe(true);
    expect(isForceUpdateRequired("0.6.2", "0.6.2")).toBe(false);
    expect(isForceUpdateRequired("0.6.3", "0.6.2")).toBe(false);
  });
});
