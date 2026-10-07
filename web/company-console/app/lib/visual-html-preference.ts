// Operator opt-in for running the scripts in agent ```viz-html blocks. The
// page is always drawn with scripts off (visual-html-stream.ts); with scripts
// on, it can navigate its own frame to a remote URL (see
// visual-html-document.ts), so running it is the operator's call.
// Device-local, like the code-font preferences.

export const VISUAL_HTML_STORAGE_KEY = "hsm.visual-html-render.v1";
const CHANGE_EVENT = "hsm:visual-html-render-change";

export function readVisualHtmlRendering(): boolean {
  try {
    return globalThis.window?.localStorage.getItem(VISUAL_HTML_STORAGE_KEY) === "on";
  } catch {
    // Blocked storage (private window, sandboxed preview) keeps the safe default.
    return false;
  }
}

export function saveVisualHtmlRendering(enabled: boolean): void {
  const target = globalThis.window;
  if (!target) return;
  try {
    target.localStorage.setItem(VISUAL_HTML_STORAGE_KEY, enabled ? "on" : "off");
  } catch {
    // Storage is blocked, so the read side keeps reporting off.
  }
  target.dispatchEvent(new CustomEvent(CHANGE_EVENT, { detail: enabled }));
}

/** `useSyncExternalStore` subscription: this tab's changes plus other tabs'. */
export function subscribeVisualHtmlRendering(onChange: () => void): () => void {
  const target = globalThis.window;
  if (!target) return () => undefined;
  const onStorage = (event: StorageEvent) => {
    if (event.key === VISUAL_HTML_STORAGE_KEY) onChange();
  };
  target.addEventListener(CHANGE_EVENT, onChange);
  target.addEventListener("storage", onStorage);
  return () => {
    target.removeEventListener(CHANGE_EVENT, onChange);
    target.removeEventListener("storage", onStorage);
  };
}
