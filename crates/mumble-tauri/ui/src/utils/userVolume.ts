import type { UserEntry } from "../types";

/**
 * Normalize a display name so fallback volume keys match consistently even if
 * capitalization or surrounding whitespace varies slightly.
 */
function normalizeUserName(name: string): string {
  return name.trim().toLowerCase();
}

/**
 * Compute the canonical persistence key for a remote user's local volume.
 *
 * Priority:
 * 1. TLS certificate hash (`user.hash`) — keeps existing stored entries valid.
 * 2. Server-scoped registered user ID (`uid:<host>:<port>:<user_id>`).
 * 3. Server-scoped normalized display name (`name:<host>:<port>:<name>`).
 */
export function getUserVolumeKey(
  user: Pick<UserEntry, "hash" | "user_id" | "name">,
  serverKey?: string,
): string | null {
  if (user.hash) {
    return user.hash;
  }
  if (user.user_id != null && user.user_id > 0) {
    return serverKey ? `uid:${serverKey}:${user.user_id}` : `uid:${user.user_id}`;
  }
  const normalized = normalizeUserName(user.name);
  if (normalized.length > 0) {
    return serverKey ? `name:${serverKey}:${normalized}` : `name:${normalized}`;
  }
  return null;
}

/**
 * Return all candidate keys (highest priority first) that may store a volume
 * override for the given user.
 */
export function getUserVolumeCandidateKeys(
  user: Pick<UserEntry, "hash" | "user_id" | "name">,
  serverKey?: string,
): string[] {
  const keys: string[] = [];
  if (user.hash) {
    keys.push(user.hash);
  }
  if (user.user_id != null && user.user_id > 0) {
    if (serverKey) keys.push(`uid:${serverKey}:${user.user_id}`);
    keys.push(`uid:${user.user_id}`);
  }
  const normalized = normalizeUserName(user.name);
  if (normalized.length > 0) {
    if (serverKey) keys.push(`name:${serverKey}:${normalized}`);
    keys.push(`name:${normalized}`);
  }
  return keys;
}

/**
 * Resolve the stored per-user volume percentage (0-200, default 100).
 */
export function lookupUserVolume(
  userVolumes: Record<string, number>,
  user: Pick<UserEntry, "hash" | "user_id" | "name">,
  serverKey?: string,
): number {
  for (const key of getUserVolumeCandidateKeys(user, serverKey)) {
    const vol = userVolumes[key];
    if (vol !== undefined) {
      return vol;
    }
  }
  return 100;
}

/**
 * Resolve the `host:port` identifier for the currently active server session.
 */
export function resolveActiveServerKey(state: {
  activeServerId: string | null;
  sessions: ReadonlyArray<{ id: string; host: string; port: number }>;
  pendingConnect: { host: string; port: number } | null;
}): string | undefined {
  const activeMeta = state.activeServerId
    ? state.sessions.find((s) => s.id === state.activeServerId)
    : undefined;
  const host = activeMeta?.host ?? state.pendingConnect?.host;
  const port = activeMeta?.port ?? state.pendingConnect?.port;
  return host && port ? `${host}:${port}` : undefined;
}
