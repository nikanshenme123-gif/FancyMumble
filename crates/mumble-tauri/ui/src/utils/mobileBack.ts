/**
 * Layered mobile back-navigation stack.
 *
 * UI layers (modals, bottom sheets, lightbox, settings sub-views, mobile drawer)
 * push a handler while open. Android's back gesture / hardware back key (and
 * browser popstate) invokes the topmost handler instead of abruptly leaving
 * the active chat connection.
 */

type BackHandler = () => boolean;

interface BackEntry {
  id: number;
  handler: BackHandler;
}

let nextId = 1;
const stack: BackEntry[] = [];

/** Register a back handler at the top of the stack; returns an unregister callback. */
export function pushMobileBackHandler(handler: BackHandler): () => void {
  const id = nextId++;
  stack.push({ id, handler });
  return () => {
    const idx = stack.findIndex((entry) => entry.id === id);
    if (idx !== -1) stack.splice(idx, 1);
  };
}

/** Invoke the topmost handler that consumes the back event; returns true if handled. */
export function dispatchMobileBack(): boolean {
  for (let i = stack.length - 1; i >= 0; i--) {
    if (stack[i].handler()) return true;
  }
  return false;
}

/** Expose global hook for Android `MainActivity` back-gesture bridge. */
export function installGlobalMobileBackBridge(fallbackHandler: () => boolean): () => void {
  const win = globalThis as unknown as { __fancyHandleBack?: () => boolean };
  win.__fancyHandleBack = () => {
    if (dispatchMobileBack()) return true;
    return fallbackHandler();
  };
  return () => {
    delete win.__fancyHandleBack;
  };
}
