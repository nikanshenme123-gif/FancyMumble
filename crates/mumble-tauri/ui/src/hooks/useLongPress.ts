import { useCallback, useRef } from "react";
import type React from "react";
import { isMobile } from "../utils/platform";

const LONG_PRESS_MS = 450;
const MOVE_CANCEL_PX = 10;

/**
 * Fires `onLongPress` on touch hold (~450ms) when running on mobile, cancelling
 * cleanly on finger movement or release, and suppressing the synthetic trailing click.
 */
export function useMobileLongPress(
  onLongPress?: (x: number, y: number) => void,
) {
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const startRef = useRef<{ x: number; y: number } | null>(null);
  const firedRef = useRef(false);

  const clear = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    startRef.current = null;
  }, []);

  const onTouchStart = useCallback(
    (e: React.TouchEvent) => {
      if (!isMobile || !onLongPress) return;
      const touch = e.touches[0];
      if (!touch) return;
      firedRef.current = false;
      const x = touch.clientX;
      const y = touch.clientY;
      startRef.current = { x, y };
      clear();
      startRef.current = { x, y };
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        firedRef.current = true;
        onLongPress(x, y);
      }, LONG_PRESS_MS);
    },
    [onLongPress, clear],
  );

  const onTouchMove = useCallback(
    (e: React.TouchEvent) => {
      if (!startRef.current) return;
      const touch = e.touches[0];
      if (!touch) return;
      const dx = Math.abs(touch.clientX - startRef.current.x);
      const dy = Math.abs(touch.clientY - startRef.current.y);
      if (dx > MOVE_CANCEL_PX || dy > MOVE_CANCEL_PX) {
        clear();
      }
    },
    [clear],
  );

  const onTouchEnd = useCallback(() => {
    clear();
  }, [clear]);

  const onClickCapture = useCallback((e: React.MouseEvent) => {
    if (firedRef.current) {
      firedRef.current = false;
      e.preventDefault();
      e.stopPropagation();
    }
  }, []);

  return { onTouchStart, onTouchMove, onTouchEnd, onTouchCancel: onTouchEnd, onClickCapture };
}
