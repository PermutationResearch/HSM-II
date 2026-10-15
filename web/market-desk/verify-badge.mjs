// A shields-style SVG badge for a verdict, embeddable anywhere with a plain
// <img>. Symbol text is attacker-controlled (any contract can name itself
// anything), so it is clamped by displayText and XML-escaped; nothing from the
// chain reaches the markup unescaped.
import { displayText } from "./symbol-key.mjs";

const STYLE = {
  "verified-equity":     { label: "verified equity",   color: "#2ea043" },
  "verified-stablecoin": { label: "verified stablecoin", color: "#2ea043" },
  "impersonation-risk":  { label: "impersonation risk", color: "#d1242f" },
  "unverified":          { label: "unverified",        color: "#6e7781" },
};

export function escapeXml(text) {
  return String(text).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&apos;" }[c]));
}

export function renderBadge({ symbol, verdict, tag = null }) {
  const style = STYLE[verdict] ?? STYLE.unverified;
  const left = escapeXml(displayText(symbol, 16) ?? "token") + (tag ? escapeXml(`·${displayText(tag, 8)}`) : "");
  const right = escapeXml(style.label);
  const lw = 12 + left.length * 6.6, rw = 12 + right.length * 6.6, w = Math.ceil(lw + rw);
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="20" role="img" aria-label="${left}: ${right}">` +
    `<title>${left}: ${right}</title>` +
    `<rect width="${lw.toFixed(1)}" height="20" fill="#24292f"/>` +
    `<rect x="${lw.toFixed(1)}" width="${rw.toFixed(1)}" height="20" fill="${style.color}"/>` +
    `<g fill="#fff" font-family="ui-monospace,Menlo,monospace" font-size="11">` +
    `<text x="6" y="14">${left}</text><text x="${(lw + 6).toFixed(1)}" y="14">${right}</text></g></svg>`;
}
