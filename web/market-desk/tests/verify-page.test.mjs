import assert from "node:assert/strict";
import { renderVerifyPage, renderLookupPage } from "../verify-page.mjs";
const base = { schema: "verify/v1", token: "0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619", symbol: "IBM", name: "IBM • Robinhood Token", decimals: 18,
  verdict: "verified-equity", identity: { kind: "robinhood-equity", evidence: ["contract answered uiMultiplier()=1"] },
  ticker: { symbol: "IBM", shared_by: 3, dominant: true, tag: "9619" }, price: { mark_usd: 236.06, mark_kind: "trade_median", oracle: null, execution_vs_oracle_pct: null },
  canonicality_of_last_trade: "unconfirmed", seen_trading: true, trust_note: "note", generated_at: 1788596864, cache_ttl_seconds: 60, probe: "live" };
const html = renderVerifyPage(base, { host: "https://x.test" });
for (const page of [html, renderLookupPage()]) {
  assert.ok(page.includes('<link rel="icon" href="data:image/svg+xml,'), "avoid an implicit request to the absent /favicon.ico");
}
assert.match(html, /<h1 hidden>Verified equity<\/h1>/); assert.match(html, /hero-badge ok">VERIFIED · ROBINHOOD EQUITY</); assert.match(html, /class="window"/); assert.match(html, /metric-card/); assert.match(html, /3 different contracts call themselves IBM\./); assert.match(html, /·9619/);
assert.match(html, /\$236\.06/); assert.match(html, /badge\.svg/); assert.doesNotMatch(html, /<script(?![^>]*\ssrc="\/shell\.js")/i, "no inline script, ever; only the shared shell");
assert.doesNotMatch(html, /\son[a-z]+=/i, "no inline event handlers");
assert.match(html, /<main class="window-body">/, "verdict must sit in a main landmark");
assert.match(html, /<meta name="description" content="IBM at 0x[0-9a-f]+: /, "verdict page must describe itself");
assert.doesNotMatch(html, /style=/i, "no inline style attributes (CSP style-src 'self')");
// Hostile chain strings are escaped everywhere they appear.
const hostile = renderVerifyPage({ ...base, symbol: '<img src=x onerror=alert(1)>', name: '"><script>x</script>', identity: { kind: "erc20", evidence: ['<b onmouseover="1">e</b>'] }, ticker: { symbol: "x", shared_by: 2, dominant: false, tag: '"><i>' } });
// Escaped text may legitimately contain the attack *words*; what must never
// appear is an unescaped tag or attribute.
// The shell's own static markup legitimately contains "><i>" (the Start
// flag), so target the hostile TAG where it is rendered: inside the ·tag code.
assert.doesNotMatch(hostile, /<img src=x/); assert.doesNotMatch(hostile, /<script>x/); assert.doesNotMatch(hostile, /<b onmouseover/); assert.doesNotMatch(hostile, /·"><i>/);
assert.match(hostile, /·&quot;&gt;&lt;i&gt;/, "the hostile tag is shown escaped");
assert.match(hostile, /&lt;b onmouseover=&quot;1&quot;&gt;/, "the hostile evidence is shown escaped, not dropped");
assert.match(hostile, /&lt;img src=x/, "escaped, not dropped");
// Oracle block renders with provenance and divergence when present.
const withOracle = renderVerifyPage({ ...base, price: { mark_usd: 233.66, mark_kind: "trade_median", oracle: { usd_approx: 230.24, round_id: "18446744073709552314", updated_at: 1788500000, stale: false, heartbeat: 86400 }, execution_vs_oracle_pct: 1.485 } });
assert.match(withOracle, /round 18446744073709552314/); assert.match(withOracle, /\+1\.49%/);
assert.match(renderVerifyPage({ ...base, verdict: "impersonation-risk" }), /hero-badge risk">IMPERSONATION RISK</);
assert.match(renderVerifyPage({ ...base, verdict: "banana" }), /Unverified/, "unknown verdict renders as unverified");
assert.match(renderLookupPage("bad address"), /bad address/); assert.match(renderLookupPage(), /title-bar/); assert.doesNotMatch(renderLookupPage('<s>'), /<s>/);
console.log("verify-page: verdict rendering, ticker sharing, oracle provenance, hostile strings escaped, no script/inline style passed");
