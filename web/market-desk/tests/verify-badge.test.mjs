import assert from "node:assert/strict";
import { renderBadge, escapeXml } from "../verify-badge.mjs";
const ok = renderBadge({ symbol: "IBM", verdict: "verified-equity", tag: "9619" });
assert.ok(ok.startsWith("<svg xmlns=") && ok.endsWith("</svg>"));
assert.match(ok, /IBM·9619/); assert.match(ok, /verified equity/); assert.match(ok, /#2ea043/);
const risk = renderBadge({ symbol: "IBM", verdict: "impersonation-risk" });
assert.match(risk, /impersonation risk/); assert.match(risk, /#d1242f/);
// Hostile symbol: markup must be neutralised, length clamped, controls stripped.
const hostile = renderBadge({ symbol: '<script>x</script>"onload="1' + "‮" + "X".repeat(500), verdict: "unverified" });
assert.doesNotMatch(hostile, /<script/); assert.doesNotMatch(hostile, /onload="1/); assert.doesNotMatch(hostile, /‮/);
assert.ok(hostile.length < 900, "clamped");
assert.match(hostile, /&lt;script&gt;/, "escaped, not silently dropped");
assert.equal(escapeXml(`a&b<c>"d'`), "a&amp;b&lt;c&gt;&quot;d&apos;");
assert.match(renderBadge({ symbol: null, verdict: "nonsense" }), /token: unverified/, "unknown verdicts render as unverified");
console.log("verify-badge: verdict styling, hostile symbol escaped and clamped, unknown verdict safe passed");
