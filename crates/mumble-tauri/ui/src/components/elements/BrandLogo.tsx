/**
 * FancyMumble unified brand mark — Apex Shield Battery (大电, Option A),
 * matching `crates/mumble-tauri/icons/brand-icon.svg` and all desktop/tray icons.
 */
import type { CSSProperties } from "react";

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
    display: "block",
    flexShrink: 0,
  };
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 512 512"
      width={size}
      height={size}
      style={style}
      className={className}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id="fmLogoBgDark" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0%" stopColor="#22252e" />
          <stop offset="100%" stopColor="#111318" />
        </linearGradient>
        <linearGradient id="fmLogoBlueCyl" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stopColor="#3f73e0" />
          <stop offset="38%" stopColor="#2558c4" />
          <stop offset="100%" stopColor="#183d8f" />
        </linearGradient>
        <linearGradient id="fmLogoGreyGrip" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0%" stopColor="#c4cad4" />
          <stop offset="45%" stopColor="#9ca3af" />
          <stop offset="100%" stopColor="#6f7785" />
        </linearGradient>
      </defs>

      <rect x="16" y="16" width="480" height="480" rx="112" ry="112" fill="url(#fmLogoBgDark)" />
      <rect x="17" y="17" width="478" height="478" rx="111" ry="111" fill="none" stroke="#ffffff" strokeOpacity="0.1" strokeWidth="2" />

      <path d="M206 94 L218 68 H294 L306 94" fill="none" stroke="#b5bac4" strokeWidth="14" strokeLinejoin="round" />
      <rect x="192" y="88" width="128" height="18" rx="8" fill="#8b929e" />

      <rect x="164" y="102" width="184" height="196" rx="28" fill="url(#fmLogoBlueCyl)" />
      <rect x="186" y="106" width="22" height="188" rx="8" fill="#ffffff" fillOpacity="0.13" />

      <g transform="translate(256, 200)">
        <path d="M-50 -48 H50 V-6 C50 24 27 46 0 60 C-27 46 -50 24 -50 -6 Z" fill="#f8fafc" />
        <path d="M-41 -39 H41 V-6 C41 19 22 37 0 49 C-22 37 -41 19 -41 -6 Z" fill="none" stroke="#1e4ba8" strokeWidth="5" />
        <path d="M8 -31 L-20 10 H-2 L-9 36 L20 -4 H2 Z" fill="#1e4ba8" />
      </g>

      <rect x="182" y="294" width="148" height="92" rx="6" fill="url(#fmLogoGreyGrip)" />
      <g fill="#5b6270">
        <circle cx="208" cy="316" r="6" /><circle cx="232" cy="316" r="6" /><circle cx="256" cy="316" r="6" /><circle cx="280" cy="316" r="6" /><circle cx="304" cy="316" r="6" />
        <circle cx="208" cy="340" r="6" /><circle cx="232" cy="340" r="6" /><circle cx="256" cy="340" r="6" /><circle cx="280" cy="340" r="6" /><circle cx="304" cy="340" r="6" />
        <circle cx="208" cy="364" r="6" /><circle cx="232" cy="364" r="6" /><circle cx="256" cy="364" r="6" /><circle cx="280" cy="364" r="6" /><circle cx="304" cy="364" r="6" />
      </g>

      <path d="M174 384 H338 L348 410 H164 Z" fill="url(#fmLogoGreyGrip)" />
      <rect x="164" y="408" width="184" height="36" rx="14" fill="url(#fmLogoBlueCyl)" />
      <rect x="164" y="408" width="184" height="6" fill="#000000" fillOpacity="0.16" />
    </svg>
  );
}
