// Wraps an agent's ```viz-html page in the document the sandboxed frame loads.
//
// What keeps the page contained (all three are required):
//
// 1. The frame is `sandbox="allow-scripts"` with no `allow-same-origin`, so
//    the page runs in an opaque origin: no console cookies, storage, or DOM.
//    No `allow-forms`, `allow-popups`, or `allow-top-navigation` either.
// 2. The policy below is the first element of the real <head>, ahead of any
//    agent markup. It forbids every network fetch (scripts, styles, images,
//    fonts, XHR/fetch/WebSocket, form posts), so the page cannot load a CDN
//    library or send data out through a request. A `<meta>` policy the agent
//    adds later can only tighten it: browsers enforce every policy present.
// 3. The frame component treats a second `load` as the page navigating
//    itself and replaces the frame (see VisualHtmlFrame).
//
// Known residual: a script can still navigate its own frame to a remote URL
// (no policy directive blocks self-navigation in today's browsers). The
// frame catches that only after the request has left. That is why running
// scripts is an operator opt-in; by default the page streams into the
// scriptless frame from visual-html-stream.ts.
//
// This file stays `.ts` with no JSX so `node --test` can load it through
// `--experimental-strip-types`.

export const VISUAL_HTML_SANDBOX = "allow-scripts";

export const VISUAL_HTML_CSP = [
  "default-src 'none'",
  "script-src 'unsafe-inline'",
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "font-src data:",
  "media-src data: blob:",
  "connect-src 'none'",
  "form-action 'none'",
  "base-uri 'none'",
].join("; ");

export const VISUAL_HTML_MAX_CHARS = 400_000;

/** Messages the frame document posts to the console. */
export const VISUAL_HTML_SIZE_MESSAGE = "viz-html:size";
/** Messages the console posts to the frame document. */
export const VISUAL_HTML_THEME_MESSAGE = "viz-html:theme";

export type VisualHtmlTheme = {
  scheme: "light" | "dark";
  /** Token name (without `--viz-`) -> CSS color, e.g. { background: "#fff" }. */
  tokens: Readonly<Record<string, string>>;
};

const TOKEN_NAME = /^[a-z][a-z0-9-]{0,40}$/;
// Colors read from the console's own computed styles; anything that could
// close the <style> element or start a new rule is dropped.
const TOKEN_VALUE = /^[#(),.%\w\s/-]{1,80}$/;

export function themeTokenCss(theme: VisualHtmlTheme): string {
  const declarations = Object.entries(theme.tokens)
    .filter(([name, value]) => TOKEN_NAME.test(name) && TOKEN_VALUE.test(value))
    .map(([name, value]) => `--viz-${name}:${value.trim()};`)
    .join("");
  return `:root{color-scheme:${theme.scheme};${declarations}}`;
}

// Runs inside the frame before agent markup. It reports content height and
// applies theme updates; it never reads anything from the console.
const FRAME_BRIDGE = `(() => {
  // The root element's box is the content height; scrollHeight never drops
  // below the frame's own height, so a frame sized by it could only grow.
  const post = () => {
    const height = Math.ceil(document.documentElement.getBoundingClientRect().height);
    if (height > 0) parent.postMessage({ type: "${VISUAL_HTML_SIZE_MESSAGE}", height }, "*");
  };
  addEventListener("message", (event) => {
    if (event.source !== parent) return;
    const data = event.data;
    if (!data || data.type !== "${VISUAL_HTML_THEME_MESSAGE}" || typeof data.css !== "string") return;
    const style = document.getElementById("viz-theme");
    if (!style) return;
    style.textContent = data.css;
  });
  addEventListener("load", post);
  new ResizeObserver(post).observe(document.documentElement);
})();`;

export const BASE_CSS =
  "html,body{margin:0;background:var(--viz-background,transparent);color:var(--viz-foreground,inherit);" +
  "font-family:ui-sans-serif,system-ui,-apple-system,'Segoe UI',sans-serif;}body{padding:12px;box-sizing:border-box;}";

export type VisualHtmlDocumentResult = { ok: true; document: string } | { ok: false; error: string };

export function buildVisualHtmlDocument(source: string, theme: VisualHtmlTheme): VisualHtmlDocumentResult {
  if (source.trim() === "") return { ok: false, error: "the HTML block is empty" };
  if (source.length > VISUAL_HTML_MAX_CHARS) {
    return { ok: false, error: `the HTML block is larger than ${VISUAL_HTML_MAX_CHARS} characters` };
  }
  // The agent page follows our <head>. A full document from the agent still
  // parses: its doctype is ignored, its <html>/<body> attributes merge into
  // ours, and its head elements land in <body>, where a CSP <meta> is inert.
  const document =
    "<!doctype html><html><head>" +
    `<meta http-equiv="Content-Security-Policy" content="${VISUAL_HTML_CSP}">` +
    '<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">' +
    `<style id="viz-theme">${themeTokenCss(theme)}</style>` +
    `<style>${BASE_CSS}</style>` +
    `<script>${FRAME_BRIDGE}</script>` +
    "</head><body>" +
    source +
    "</body></html>";
  return { ok: true, document };
}
