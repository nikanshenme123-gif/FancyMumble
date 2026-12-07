/**
 * Fancy Mumble brand mark - the rounded square with the letter "M".
 * Used by the welcome wizard, the connect page, the title bar, and the
 * branded updater bootstrapper window.
 *
 * Uses `--color-accent` and `--color-text-on-accent` with safe fallback
 * literals so it adapts to the active theme while remaining resilient.
 */
import type { CSSProperties } from "react";
import styles from "./BrandLogo.module.css";

type BrandLogoProps = Readonly<{
  /** Edge length in pixels. Defaults to 64. */
  size?: number;
  /** Optional className passed through to the root element. */
  className?: string;
}>;

export default function BrandLogo({ size = 64, className }: BrandLogoProps) {
  const style: CSSProperties = {
    width: `${size}px`,
    height: `${size}px`,
    minWidth: `${size}px`,
    minHeight: `${size}px`,
    maxWidth: `${size}px`,
    maxHeight: `${size}px`,
    fontSize: `${Math.round(size * 0.5)}px`,
  };
  const rootClass = className
    ? `${styles.logo} ${className}`
    : styles.logo;
  return (
    <div className={rootClass} style={style} aria-hidden="true">
      <span className={styles.glyph}>M</span>
    </div>
  );
}
