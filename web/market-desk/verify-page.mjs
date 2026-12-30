// Human-readable rendering of a verify/v1 verdict in the reference's Windows 98
// "OS" idiom. Server-rendered, no script, external stylesheet only (CSP). Every
// string that originates on-chain (symbol, name, address, evidence) is escaped.
import { escapeXml as esc } from "./verify-badge.mjs";

const VERDICT = {
  "verified-equity":     { title: "Verified equity",     badge: "VERIFIED · ROBINHOOD EQUITY", cls: "ok",      plain: "This is a Robinhood tokenized stock or ETF. Its exact address is listed in Robinhood’s official asset directory." },
  "verified-stablecoin": { title: "Verified stablecoin", badge: "VERIFIED · STABLECOIN",       cls: "stable",  plain: "This address is on the operator's stablecoin allowlist." },
  "impersonation-risk":  { title: "Impersonation risk",  badge: "IMPERSONATION RISK",          cls: "risk",    plain: "Another contract with this exact ticker is a verified issuer token. This one is not." },
  "unverified":          { title: "Unverified",          badge: "UNVERIFIED",                  cls: "unknown", plain: "Nothing is proven either way. This is not the same as fake — most memecoins land here." },
};
const usd = (n) => n === null || n === undefined ? "—" : (n >= 1 ? `$${Number(n).toLocaleString(undefined, { maximumFractionDigits: 2 })}` : `$${Number(n).toPrecision(4)}`);
const when = (ts) => ts ? new Date(ts * 1000).toISOString().replace("T", " ").slice(0, 19) + " UTC" : "—";
const shortId = (id) => (id.length > 18 ? `${id.slice(0, 10)}…${id.slice(-4)}` : id);

// Where the token actually traded in this indexer's window. A token whose
// volume is split across pools, or whose pools disagree on price, is one
// whose "market price" is a claim to check, not a fact to quote.
function poolsSection(pools) {
  if (!pools?.count) return `<p class="muted">No pools observed in this indexer's window.</p>`;
  const plural = pools.count === 1 ? "" : "s";
  const spread = pools.price_spread_pct === null || pools.price_spread_pct === undefined ? "" : `; last prices across pools differ by <b>${pools.price_spread_pct}%</b>`;
  const rows = pools.listed.map((p) => `<tr><td><code title="${esc(p.pool_id)}">${esc(shortId(p.pool_id))}</code>${p.hops > 1 ? ` <span class="muted">route · ${p.hops} pools</span>` : ""}</td><td>${esc(p.venue ?? "—")}</td><td>${p.trades}</td><td>${usd(p.usd)}</td><td>${p.share_pct ?? "—"}%</td><td>${usd(p.last_price)}</td></tr>`).join("");
  return `<p>Traded in <b>${pools.count}</b> pool${plural} in this window; the largest carries <b>${pools.dominant_share_pct ?? "—"}%</b> of ${usd(pools.window_usd)} volume${spread}.</p>
<table class="pools"><thead><tr><th>pool</th><th>venue</th><th>trades</th><th>volume</th><th>share</th><th>last price</th></tr></thead><tbody>${rows}</tbody></table>
<p class="muted">${esc(pools.note ?? "")}</p>`;
}

const DEFAULT_DESCRIPTION = "Is this contract the real ticker? Contract-level verification of Robinhood Chain (4663) tokens: verified equity, verified stablecoin, impersonation risk, or unverified.";

function shell({ title, description = DEFAULT_DESCRIPTION, tag, h1, badge, badgeClass, jump, body, status }) {
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${title}</title>
<meta name="description" content="${description}">
<link rel="icon" href="data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 100 100'><text y='.9em' font-size='90'>📟</text></svg>">
<link rel="stylesheet" href="/verify.css"></head>
<body><div class="desktop">
<nav class="desktop-icons" aria-label="Desktop"><a class="desktop-icon" href="/"><span class="glyph">📟</span><span class="label">Live Tape</span></a><a class="desktop-icon" href="/stocks"><span class="glyph">🏦</span><span class="label">Stock Screener</span></a><a class="desktop-icon" href="/portfolio"><span class="glyph">🧮</span><span class="label">Portfolio Lab</span></a><a class="desktop-icon selected" href="/verify"><span class="glyph">🔍</span><span class="label">Verify Token</span></a><a class="desktop-icon" href="/api/status"><span class="glyph">📈</span><span class="label">Status</span></a></nav>
<div class="window">
<div class="title-bar"><div class="title-bar-icon">RH</div><div class="title-bar-text">${title}</div><div class="title-bar-controls"><button type="button" data-win="min" aria-label="Minimize">_</button><button type="button" data-win="max" aria-label="Maximize">▢</button><span aria-hidden="true">✕</span></div></div>
<div class="hero"><div class="hero-tag">${tag}</div>${h1}${badge ? `<div class="hero-badge ${badgeClass}">${badge}</div>` : ""}</div>
<div class="jump-bar">${jump}<form class="lookup" method="get" action="/verify"><input name="address" placeholder="paste a token address 0x…" pattern="0x[0-9a-fA-F]{40}" required autocomplete="off"><button>verify</button></form></div>
<main class="window-body">${body}</main>
<div class="status-bar">${status}<span id="win-status">verify/v1</span></div>
</div></div>
<div class="taskbar"><button type="button" class="start" id="start-button" aria-haspopup="true" aria-expanded="false" aria-controls="start-menu"><span class="flag"><i></i><i></i><i></i><i></i></span>Start</button><div class="tasks"><a class="task" href="/">📟 <span class="label">Live Tape</span></a><a class="task" href="/stocks">🏦 <span class="label">Stock Screener</span></a><a class="task" href="/portfolio">🧮 <span class="label">Portfolio Lab</span></a><a class="task active" href="/verify">🔍 <span class="label">Verify Token</span></a></div><div class="tray"><span id="clock">--:--:-- NYC</span></div></div>
<nav class="start-menu" id="start-menu" aria-label="Start menu" hidden><div class="band">Robinhood 98</div><ul>
<li><a href="/">📟 Live Tape</a></li><li><a href="/stocks">🏦 Stock Screener</a></li><li><a href="/portfolio">🧮 Portfolio Lab</a></li><li><a href="/verify">🔍 Verify Token</a></li><li><a href="/api/status">📈 Status (JSON)</a></li>
<li class="sep"></li><li><a href="/api/tape">📄 Tape (JSON)</a></li><li><a href="https://robinhoodchain.blockscout.com" target="_blank" rel="noopener noreferrer">🌐 Blockscout</a></li>
</ul></nav>
<script src="/shell.js"></script>
</body></html>`;
}

export function renderVerifyPage(v, { host = "" } = {}) {
  const d = VERDICT[v.verdict] ?? VERDICT.unverified;
  const sym = esc(v.symbol ?? "?");
  const name = esc(v.name ?? "");
  const shared = v.ticker?.shared_by > 1;
  const o = v.price?.oracle;
  const valClass = v.verdict === "impersonation-risk" ? "red" : v.verdict?.startsWith("verified") ? "green" : "gray";
  const evidence = (v.identity?.evidence ?? []).map((e) => `<li>${esc(e)}</li>`).join("");
  const divergence = v.price?.execution_vs_oracle_pct;
  const body = `
<h2 id="sec-verdict">1. Verdict</h2>
<div class="lead-box ${d.cls === "risk" ? "risk" : d.cls === "unknown" ? "" : "ok"}"><b>${esc(d.title)}.</b> ${esc(d.plain)}<br><span class="addr">contract <code>${esc(v.token)}</code></span></div>
<div class="metric-grid">
  <div class="metric-card"><div class="metric-label">Verdict</div><div class="metric-val ${valClass}">${esc(d.title)}</div><div class="metric-sub">${esc(v.identity?.kind ?? "unknown")}</div></div>
  <div class="metric-card"><div class="metric-label">Recent trade price</div><div class="metric-val">${usd(v.price?.mark_usd)}</div><div class="metric-sub">${v.price?.mark_kind === "trade_median" ? "median of recent observed trades" : "no trades observed"}</div></div>
  <div class="metric-card"><div class="metric-label">Chainlink reference</div><div class="metric-val">${o ? usd(o.usd_approx) : "—"}</div><div class="metric-sub">${o ? `round ${esc(o.round_id)} · ${o.stale ? "STALE" : "fresh"}${divergence !== null && divergence !== undefined ? ` · trades ${divergence >= 0 ? "+" : ""}${divergence.toFixed(2)}% vs oracle` : ""}` : "No authenticated reference available"}</div></div>
  <div class="metric-card"><div class="metric-label">Ticker shared by</div><div class="metric-val ${shared ? "red" : ""}">${v.ticker?.shared_by ?? 1}</div><div class="metric-sub">${shared ? `contract${v.ticker.shared_by === 1 ? "" : "s"} · this one is ${v.ticker.dominant ? "the most traded" : "not the most traded"} · tag ·${esc(v.ticker.tag ?? "")}` : "no other contract uses this ticker"}</div></div>
</div>
<h2 id="sec-why">2. Why</h2>
<ul>${evidence}</ul>
${shared ? `<div class="lead-box risk"><b class="warn">${v.ticker.shared_by} different contracts call themselves ${sym}.</b> Never trust the ticker alone — this one is identified by the tag <code>·${esc(v.ticker.tag ?? "")}</code> and by its address.</div>` : ""}
<h2 id="sec-numbers">3. Numbers</h2>
<ul>
  <li><b>Name:</b> ${name || "—"} · <b>Decimals:</b> ${v.decimals ?? "—"}</li>
  <li><b>Seen trading:</b> ${v.seen_trading ? `yes · last trade <code>${esc(v.canonicality_of_last_trade ?? "unconfirmed")}</code>` : "not yet in this indexer's window"}</li>
  ${o ? `<li><b>Oracle round:</b> <code>${esc(o.round_id)}</code> updated ${when(o.updated_at)} · ${o.stale ? '<span class="warn">stale</span>' : "fresh"} against a ${o.heartbeat}s heartbeat</li>` : ""}
</ul>
<h2 id="sec-pools">4. Pools</h2>
${poolsSection(v.pools)}
<h2 id="sec-links">5. Links</h2>
<p class="links"><a href="https://dexscreener.com/robinhood/${esc(v.token)}" target="_blank" rel="noopener noreferrer">dexscreener →</a> &nbsp; <a href="https://robinhoodchain.blockscout.com/address/${esc(v.token)}" target="_blank" rel="noopener noreferrer">blockscout →</a> &nbsp; <a href="/api/verify/${esc(v.token)}">raw JSON →</a> &nbsp; <a href="/">live tape →</a></p>
<p class="muted">Embed the badge: <code>&lt;img src="${esc(host)}/api/verify/${esc(v.token)}/badge.svg"&gt;</code></p>
<p><img src="/api/verify/${esc(v.token)}/badge.svg" alt="${sym}: ${esc(d.title)}" height="20"></p>`;
  const jump = [["#sec-verdict", "1. Verdict"], ["#sec-why", "2. Why"], ["#sec-numbers", "3. Numbers"], ["#sec-pools", "4. Pools"], ["#sec-links", "5. Links"]]
    .map(([h, t]) => `<a href="${h}" class="jump-link">${t}</a>`).join("") + `<a href="/api/verify/${esc(v.token)}" class="jump-link dark">★ raw JSON</a>`;
  return shell({ description: esc(`${v.symbol ?? "?"} at ${v.token}: ${d.title}. ${d.plain}`),
    title: `Robinhood Chain Verify — ${sym} — ${esc(d.title)}`,
    tag: `Robinhood Chain 4663 · token verification · ${esc(v.schema ?? "verify/v1")}`,
    h1: `<h1><span class="hero-sym">${sym}</span> ${name ? `<span class="muted">${name}</span>` : ""}</h1><h1 hidden>${esc(d.title)}</h1>`,
    badge: esc(d.badge), badgeClass: d.cls, jump, body,
    status: `<span>${esc(v.trust_note ?? "")}</span><span>checked ${when(v.generated_at)}</span><span>probe: ${esc(v.probe ?? "")} · cache ${v.cache_ttl_seconds ?? 60}s</span>`,
  });
}

export function renderLookupPage(error = null) {
  return shell({
    title: "Robinhood Chain Verify — is this the real one?",
    tag: "Robinhood Chain 4663 · token verification",
    h1: `<h1>Is this the real one?</h1>`,
    badge: "CONTRACT-PROVEN IDENTITY", badgeClass: "ok",
    jump: `<a href="/" class="jump-link">← live tape</a><a href="/api/status" class="jump-link">status</a>`,
    body: `<h2>1. Paste a token address</h2><div class="lead-box">Any Robinhood Chain token. Stock identity uses the exact chain and contract address published in Robinhood’s official asset directory. A copied ticker or compatible interface does not pass. Stablecoins use a separate configured address allowlist.</div>${error ? `<p class="warn">${esc(error)}</p>` : ""}<h2>2. Try the IBM pair</h2><ul><li><a class="links" href="/verify/0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619">0x980d…9619</a> — the real tokenized IBM</li><li><a class="links" href="/verify/0xade76ad1f5249e7d90a04837568ebf386f0ac201">0xade7…c201</a> — a memecoin that also calls itself IBM</li></ul>`,
    status: `<span>stock identity from the official Robinhood address directory; prices are provider testimony</span>`,
  });
}
