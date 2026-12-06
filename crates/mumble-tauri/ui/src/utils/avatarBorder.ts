import type React from "react";
import type { FancyProfile } from "../types";
import { AVATAR_BORDERS, DECORATIONS } from "../pages/settings/profileData";

/**
 * Resolve CSS border/glow styles for a user's `avatarBorder` setting.
 *
 * When `compact` is true (e.g. small 24-36px list or message avatars),
 * thick borders are clamped to 2px so the ring remains crisp without
 * squeezing the inner image.
 */
export function resolveAvatarBorder(
  profile: FancyProfile,
  options?: { compact?: boolean },
): React.CSSProperties {
  const compact = options?.compact ?? false;
  const id = profile.avatarBorder ?? "default";
  if (id === "custom" && profile.avatarBorderCustom) {
    return { border: profile.avatarBorderCustom };
  }
  const preset = AVATAR_BORDERS.find((b) => b.id === id);
  if (!preset) return {};
  if (compact && (id === "default" || id === "none")) {
    return {};
  }

  let border = preset.border;
  if (compact && border && border !== "none") {
    border = border.replace(/^\d+px\b/, "2px");
  }

  const out: React.CSSProperties = { border };
  if (preset.shadow) {
    out.boxShadow = compact ? preset.shadow.replace(/20px/g, "8px").replace(/10px/g, "5px") : preset.shadow;
  }
  if (preset.outline) {
    out.outline = preset.outline;
  }
  if (id === "rainbow") {
    out.backgroundImage =
      "linear-gradient(var(--color-bg-secondary, #1a1a2e), var(--color-bg-secondary, #1a1a2e)), " +
      "conic-gradient(#ef4444, #f97316, #eab308, #22c55e, #3b82f6, #8b5cf6, #ef4444)";
    out.backgroundOrigin = "border-box";
    out.backgroundClip = "padding-box, border-box";
  }
  return out;
}

/** Return true when the profile specifies a visible non-default avatar frame. */
export function hasVisibleAvatarBorder(profile: FancyProfile): boolean {
  const id = profile.avatarBorder ?? "default";
  if (id === "default" || id === "none") return false;
  if (id === "custom") return Boolean(profile.avatarBorderCustom?.trim());
  return true;
}

/** Return the decoration preview glyph/emoji if a non-none decoration is active. */
export function getProfileDecorationPreview(profile: FancyProfile): string | null {
  const id = profile.decoration ?? "none";
  if (!id || id === "none") return null;
  return DECORATIONS.find((d) => d.id === id)?.preview ?? null;
}
