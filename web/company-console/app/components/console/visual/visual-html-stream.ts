// The scriptless frame an agent's ```viz-html page streams into.
//
// Every viz-html block is drawn as it arrives by @alphanimble/streamhtml,
// which repairs half-written HTML and patches the DOM chunk by chunk. The
// console writes that DOM into a frame built from `buildStreamFrameShell`.
// What keeps it contained:
//
// 1. The frame is `sandbox="allow-same-origin"` with no `allow-scripts`.
//    Nothing in it runs: no <script>, no inline handlers, no javascript:
//    URLs, and no <meta> refresh (the sandbox also sets the automatic-features
//    flag). Same origin only lets the console write into the frame; a page
//    that cannot run code gains nothing from it.
// 2. The policy below is the first element of the frame's <head>, so every
//    fetch the page could trigger (images, stylesheets, @import, fonts,
//    nested frames, objects, prefetch) is refused. DNS prefetch is off.
// 3. `guardStaticFrameDocument` cancels link clicks, the one navigation a
//    reader could still trigger. Forms and popups are already sandboxed.
//
// The sanitizer config is a second line, not the boundary: streamhtml 0.1.0
// writes un-sanitized markup while a non-table block is still streaming
// (it sanitizes once the stream settles), so everything above must hold for
// raw agent HTML. scripts/visual-html-stream-browser.test.mjs proves that in
// a real browser.
//
// Scripts run only in the separate frame from visual-html-document.ts, and
// only when the operator allows it.
//
// This file stays `.ts` with no JSX so `node --test` can load it through
// `--experimental-strip-types`.

import type * as StreamHtmlModule from "@alphanimble/streamhtml";
import { BASE_CSS, themeTokenCss, type VisualHtmlTheme } from "./visual-html-document";

export const STREAM_FRAME_SANDBOX = "allow-same-origin";

export const STREAM_FRAME_CSP = [
  "default-src 'none'",
  "style-src 'unsafe-inline'",
  "img-src data:",
  "font-src data:",
  "media-src data:",
  "form-action 'none'",
  "base-uri 'none'",
].join("; ");

/** The element streamhtml renders into, inside the frame's <body>. */
export const STREAM_FRAME_ROOT_ID = "viz-stream-root";
export const STREAM_FRAME_THEME_ID = "viz-theme";

const INLINE_IMAGE = String.raw`data:image\/(?:png|gif|jpeg|webp|avif|svg\+xml)[;,]`;
/** The only URLs a settled page keeps: in-page fragments and inline images. */
const SAFE_URL = new RegExp(`^(?:#|${INLINE_IMAGE})`, "i");
const URL_ATTRIBUTES = new Set([
  "href", "xlink:href", "src", "srcset", "poster", "action", "formaction", "data", "background", "cite", "longdesc", "ping",
]);

/**
 * DOMPurify config for `configureSanitizer`. It replaces streamhtml's
 * defaults, so the forbidden-tag list repeats theirs. DOMPurify tests every
 * non-URL attribute value against ALLOWED_URI_REGEXP too, so it keeps
 * DOMPurify's own shape (plain values and relative paths pass) minus the
 * remote schemes streamhtml added; the URL attributes are narrowed by the
 * hook in `configureStreamSanitizer`.
 */
export const STREAM_SANITIZER_CONFIG = {
  ALLOWED_URI_REGEXP: new RegExp(`^(?:#|${INLINE_IMAGE}|[^a-z]|[a-z+.-]+(?:[^a-z+.\\-:]|$))`, "i"),
  FORBID_TAGS: ["script", "iframe", "object", "embed", "form", "link", "meta", "base", "frame", "frameset", "noscript"],
  FORBID_ATTR: ["onerror", "onload", "onclick", "onmouseover", "ping", "srcset", "formaction", "action", "background"],
  FORCE_BODY: true,
};

const configuredSanitizers = new WeakSet<object>();

/**
 * Applies the config above to streamhtml's sanitizer and drops every URL
 * attribute that is not a fragment or an inline image (relative and
 * protocol-relative paths included). Idempotent per DOMPurify instance.
 */
export function configureStreamSanitizer(module: Pick<typeof StreamHtmlModule, "configureSanitizer" | "DOMPurify">): void {
  module.configureSanitizer(STREAM_SANITIZER_CONFIG);
  if (configuredSanitizers.has(module.DOMPurify)) return;
  configuredSanitizers.add(module.DOMPurify);
  module.DOMPurify.addHook("uponSanitizeAttribute", (_node, data) => {
    if (URL_ATTRIBUTES.has(data.attrName) && !SAFE_URL.test(data.attrValue.trim())) data.keepAttr = false;
  });
}

// streamhtml's base styles (styles.css from @alphanimble/streamhtml 0.1.0,
// MIT, Alphanimble), cut to the parts this frame uses. They live in the
// frame, not in the console's global CSS.
const STREAM_CSS = [
  ".sh-root{line-height:1.6;overflow-wrap:break-word}",
  ".sh-streaming,.sh-streaming .sh-live-active{overflow-anchor:none}",
  ".sh-block{contain:layout style}",
  ".sh-stable{animation:sh-fade-in .15s ease forwards}",
  ".sh-streaming .sh-stable{animation:none}",
  ".sh-streaming .sh-live-active{position:relative}",
  ".sh-streaming .sh-stream-chunk{display:inline;animation:sh-chunk-in 220ms ease-out both}",
  "@media (prefers-reduced-motion:reduce){.sh-streaming .sh-stream-chunk,.sh-stable{animation:none}}",
  "@keyframes sh-fade-in{from{opacity:.6}to{opacity:1}}",
  "@keyframes sh-chunk-in{from{opacity:.45}to{opacity:1}}",
  ".sh-caret{display:inline-block;width:.55em;min-width:8px;height:1em;background:currentColor;border-radius:2px;" +
    "margin-left:3px;vertical-align:text-bottom;animation:sh-caret-blink 1.1s ease-in-out infinite;overflow-anchor:none}",
  ".sh-caret.sh-caret-float{position:absolute;left:0;top:0;margin:0;z-index:2;pointer-events:none}",
  ".sh-caret.sh-caret-hidden{visibility:hidden;opacity:0;animation:none}",
  "@keyframes sh-caret-blink{0%,100%{opacity:1}50%{opacity:.35}}",
  ".sh-streaming .sh-live{min-height:1em}",
  ".sh-streaming table,.sh-live table{table-layout:fixed;width:100%}",
  ".sh-streaming .sh-live tr[data-sh-partial]{opacity:.85}",
].join("");

/** The frame document, before any agent markup. It contains no script. */
export function buildStreamFrameShell(theme: VisualHtmlTheme): string {
  return (
    "<!doctype html><html><head>" +
    `<meta http-equiv="Content-Security-Policy" content="${STREAM_FRAME_CSP}">` +
    '<meta http-equiv="x-dns-prefetch-control" content="off">' +
    '<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">' +
    `<style id="${STREAM_FRAME_THEME_ID}">${themeTokenCss(theme)}</style>` +
    `<style>${BASE_CSS}${STREAM_CSS}</style>` +
    `</head><body><div id="${STREAM_FRAME_ROOT_ID}"></div></body></html>`
  );
}

/**
 * Cancels link activation inside the frame. The listener belongs to the
 * console, so it runs although the frame itself cannot run script.
 * Self-contained on purpose: the browser test serializes it into its host page.
 */
export function guardStaticFrameDocument(doc: Document): () => void {
  const cancelLink = (event: Event) => {
    // The nodes come from the frame's realm, so `instanceof Element` from the
    // console's realm would be false; match on the element name instead.
    const throughLink = event
      .composedPath()
      .some((node) => "localName" in node && (node.localName === "a" || node.localName === "area"));
    if (throughLink) event.preventDefault();
  };
  doc.addEventListener("click", cancelLink, true);
  doc.addEventListener("auxclick", cancelLink, true);
  return () => {
    doc.removeEventListener("click", cancelLink, true);
    doc.removeEventListener("auxclick", cancelLink, true);
  };
}
