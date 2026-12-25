import { useCallback, useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import styles from "./Modal.module.css";

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "textarea:not([disabled])",
  "input:not([disabled]):not([type=\"hidden\"])",
  "select:not([disabled])",
  "[tabindex]:not([tabindex=\"-1\"])",
].join(", ");

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter((el) => {
    if (el.hasAttribute("inert") || el.closest("[inert]")) return false;
    const style = window.getComputedStyle(el);
    return style.display !== "none" && style.visibility !== "hidden";
  });
}

interface ModalProps {
  /** Invoked when the modal requests dismissal (Esc or backdrop click). */
  readonly onClose: () => void;
  /** The dialog box.  Provide your own styled container (a `div` or `form`);
   *  the modal only supplies the centered, dimmed backdrop + behaviours. */
  readonly children: ReactNode;
  /** Dismiss when the backdrop (not the content) is clicked.  Default true. */
  readonly closeOnOverlayClick?: boolean;
  /** Dismiss on Escape.  Default true. */
  readonly closeOnEsc?: boolean;
  /** Extra class on the backdrop, e.g. to add a blur.  Use for additive
   *  styles that don't conflict with the base overlay. */
  readonly overlayClassName?: string;
  /** Explicit z-index for the backdrop (inline, so it reliably wins over the
   *  default).  Use when a modal must stack above another modal. */
  readonly zIndex?: number;
}

/**
 * Shared modal scaffold: a portalled, dimmed, centered backdrop that closes on
 * Escape and backdrop click, traps keyboard Tab focus inside the topmost modal,
 * and restores focus on unmount.  The caller owns the dialog box (its content +
 * styling); the modal only manages the backdrop, focus trap, and dismissal.
 */
export function Modal({
  onClose,
  children,
  closeOnOverlayClick = true,
  closeOnEsc = true,
  overlayClassName,
  zIndex,
}: ModalProps) {
  const overlayRef = useRef<HTMLDivElement>(null);

  const isTopmostModal = useCallback(() => {
    const overlay = overlayRef.current;
    if (!overlay) return false;
    const overlays = document.querySelectorAll("[data-modal-overlay]");
    return overlays.length === 0 || overlays[overlays.length - 1] === overlay;
  }, []);

  const handleKeyDown = useCallback(
    (e: KeyboardEvent) => {
      if (!isTopmostModal()) return;

      if (closeOnEsc && e.key === "Escape") {
        e.preventDefault();
        onClose();
        return;
      }

      if (e.key === "Tab" && overlayRef.current) {
        const focusables = getFocusableElements(overlayRef.current);
        if (focusables.length === 0) {
          e.preventDefault();
          return;
        }
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const active = document.activeElement;
        if (e.shiftKey) {
          if (active === first || !overlayRef.current.contains(active)) {
            e.preventDefault();
            last.focus();
          }
        } else if (active === last || !overlayRef.current.contains(active)) {
          e.preventDefault();
          first.focus();
        }
      }
    },
    [closeOnEsc, isTopmostModal, onClose],
  );

  // Move focus into the modal on mount (respecting child `autoFocus`) and
  // restore focus to the previously active trigger when unmounted.
  useEffect(() => {
    const prevFocused = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const overlay = overlayRef.current;
    if (overlay && !overlay.contains(document.activeElement)) {
      const focusables = getFocusableElements(overlay);
      if (focusables.length > 0) {
        focusables[0].focus();
      } else {
        overlay.focus();
      }
    }
    return () => {
      if (prevFocused && prevFocused.isConnected) {
        prevFocused.focus();
      }
    };
  }, []);

  useEffect(() => {
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [handleKeyDown]);

  // `mousedown` (not `click`) so a text selection that ends outside the box
  // does not dismiss the dialog.  Only a press that starts on the backdrop
  // itself counts.
  const handleOverlayMouseDown = (e: React.MouseEvent) => {
    if (closeOnOverlayClick && e.target === e.currentTarget) onClose();
  };

  return createPortal(
    <div
      ref={overlayRef}
      data-modal-overlay="1"
      tabIndex={-1}
      className={overlayClassName ? `${styles.overlay} ${overlayClassName}` : styles.overlay}
      style={zIndex != null ? { zIndex } : undefined}
      onMouseDown={handleOverlayMouseDown}
    >
      {children}
    </div>,
    document.body,
  );
}
