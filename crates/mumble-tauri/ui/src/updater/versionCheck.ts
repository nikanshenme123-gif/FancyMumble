/** SemVer comparison helper for forced-update enforcement. */

export type SemVer = readonly [major: number, minor: number, patch: number];

/** Parse a SemVer string such as "0.6.2" or "v1.2.3-beta.1". */
export function parseSemver(raw: string): SemVer | null {
  const cleaned = raw.trim().replace(/^v/i, "").split(/[-+]/, 1)[0];
  const parts = cleaned.split(".");
  if (parts.length < 2 || parts.length > 3) return null;
  const nums = parts.map((p) => (/^\d+$/.test(p) ? Number(p) : Number.NaN));
  if (nums.some((n) => !Number.isFinite(n))) return null;
  return [nums[0], nums[1], nums[2] ?? 0];
}

/**
 * Returns `true` when the client must be forcibly updated before continuing:
 * - at least 1 major version behind (`1.0.0` vs `0.x.y`),
 * - at least 1 minor version behind (`0.6.0` vs `0.5.x`, treated as a major release in 0.x), or
 * - at least 2 patch versions behind within the same minor (`0.6.2` vs `0.6.0`).
 */
export function isForceUpdateRequired(currentVersion: string, remoteVersion: string): boolean {
  const cur = parseSemver(currentVersion);
  const rem = parseSemver(remoteVersion);
  if (!cur || !rem) return false;
  if (rem[0] !== cur[0]) return rem[0] > cur[0];
  if (rem[1] !== cur[1]) return rem[1] > cur[1];
  return rem[2] - cur[2] >= 2;
}
