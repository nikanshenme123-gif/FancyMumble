import { invoke } from "@tauri-apps/api/core";
import type { FancyProfile } from "../../types";
import { serializeProfile, dataUrlToBytes } from "../../profileFormat";
import { invalidateUserAvatar, invalidateUserComment } from "../../lazyBlobs";
import { saveProfileData, type ProfileData } from "./profileData";

export type ProfileSyncStatus = "idle" | "saving" | "synced" | "savedLocal" | "error";

export interface SyncProfileParams {
  profile: FancyProfile;
  bio: string;
  avatarDataUrl: string | null;
  identityLabel: string | null;
  shouldSyncToServer: boolean;
  ownSession: number | null;
}

/**
 * Persist profile data locally and, when connected with the matching identity,
 * push `comment` + `texture` to the server and invalidate local blob caches.
 *
 * Designed as a standalone async function (not tied to React component lifecycle)
 * so navigating away from Settings never aborts an in-flight save/sync.
 */
export async function persistAndSyncProfile(params: SyncProfileParams): Promise<ProfileSyncStatus> {
  const {
    profile,
    bio,
    avatarDataUrl,
    identityLabel,
    shouldSyncToServer,
    ownSession,
  } = params;

  const data: ProfileData = {
    profile,
    bio,
    avatarDataUrl,
    pendingServerSync: !shouldSyncToServer,
  };

  await saveProfileData(data, identityLabel);

  if (!shouldSyncToServer) {
    return "savedLocal";
  }

  const comment = serializeProfile(profile, bio);
  await invoke("set_user_comment", { comment });

  const texture = avatarDataUrl ? dataUrlToBytes(avatarDataUrl) : [];
  await invoke("set_user_texture", { texture });

  if (ownSession !== null) {
    invalidateUserComment(ownSession);
    invalidateUserAvatar(ownSession);
  }

  // Clear pendingServerSync once the server accepted both updates.
  await saveProfileData(
    { profile, bio, avatarDataUrl, pendingServerSync: false },
    identityLabel,
  );

  return "synced";
}
