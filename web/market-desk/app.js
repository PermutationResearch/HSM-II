const DATA_FILES = ["status", "overview", "tape", "closed", "traders", "tokens", "flow", "radar"];
const LANDSCAPE_MODE_KEY = 'rh98-landscape-mode-v1';
const LANDSCAPE_RANGE_KEY = 'rh98-landscape-range-v1';
const LANDSCAPE_RANGE_SECONDS = { '2m': 5, '12m': 30, '1h': 150, '24h': 3600 };
let savedLandscapeMode = 'volume';
try { if (localStorage.getItem(LANDSCAPE_MODE_KEY) === 'delta') savedLandscapeMode = 'delta'; } catch {}
let savedLandscapeRange = '2m';
try { const saved = localStorage.getItem(LANDSCAPE_RANGE_KEY); if (Object.hasOwn(LANDSCAPE_RANGE_SECONDS, saved)) savedLandscapeRange = saved; } catch {}
const state = {
  window: "24h",
  stocks: false,
  follow: true,
  sound: false,
  filter: "",
  activeOnly: true,
  sort: "realized_pnl",
  minUsd: 0,
  rate: { count: 0, since: Date.now(), perSecond: 0 },
  tab: "tokens",
  session: { usd: 0, fills: 0, buys: 0, sells: 0, since: Date.now() },
  data: {},
  snapshotTs: null,
  feed: { mode: "loading", socket: null, reconnects: 0, hasConnected: false, reorgRevision: 0 },
  observationRows: [],
  observationIds: new Set(),
  observationGaps: 0,
  observationRecoveryError: null,
  landscapeMode: savedLandscapeMode,
  landscapeRange: savedLandscapeRange,
  trail: { token: null, data: null, loading: false, error: null },
};

const collidingTokens = new Set();

const collisionTags = new Map();
const shadowTokens = new Set();

function refreshCollisions() {
  collidingTokens.clear();
  collisionTags.clear();
  shadowTokens.clear();
  for (const collision of state.data.status?.symbols?.collisions || []) {
    for (const token of collision.tokens) {
      collidingTokens.add(token.address);
      collisionTags.set(token.address, token.tag);
      if (collision.issuer_in_group && !token.issuer) shadowTokens.add(token.address);
    }
  }
}

const tagFor = (token) => collisionTags.get(token) || String(token).slice(-6);

const $ = (id) => document.getElementById(id);
const make = (tag, className, text) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
};
const append = (parent, ...children) => {
  for (const child of children) parent.append(child instanceof Node ? child : document.createTextNode(String(child)));
  return parent;
};
// /api/status reports dollar anchors as contract identities ({address, symbol, decimals});
// older builds reported bare symbols. Render a name either way, never the object.
const anchorNames = (anchors) => (Array.isArray(anchors) ? anchors : [])
  .map((a) => (typeof a === "string" ? a : a?.symbol || a?.address || ""))
  .filter(Boolean)
  .join("/");

const escapeHtml = (value) => String(value).replace(/[&<>"']/g, (char) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#039;",
}[char]));

function usd(value, compact = true) {
  if (value === null || value === undefined || !Number.isFinite(Number(value))) return "—";
  const n = Number(value);
  const absolute = Math.abs(n);
  if (absolute >= 1e9) return `$${(n / 1e9).toFixed(2)}B`;
  if (absolute >= 1e6) return `$${(n / 1e6).toFixed(2)}M`;
  if (absolute >= 1e4 && compact) return `$${Math.round(n).toLocaleString()}`;
  return `$${n.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

function signed(value) {
  if (value === null || value === undefined || !Number.isFinite(Number(value))) return "—";
  return `${Number(value) >= 0 ? "+" : "-"}${usd(Math.abs(Number(value)))}`;
}

function pct(value, digits = 1) {
  if (value === null || value === undefined || !Number.isFinite(Number(value))) return "—";
  return `${Number(value) >= 0 ? "+" : ""}${Number(value).toFixed(digits)}%`;
}

function count(value) {
  if (value === null || value === undefined) return "—";
  const n = Number(value);
  if (n >= 1e9) return `${(n / 1e9).toFixed(2)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e4) return `${(n / 1e3).toFixed(1)}K`;
  return n.toLocaleString();
}

function tokenCount(value) {
  if (value === null || value === undefined) return "—";
  const n = Number(value);
  if (n >= 1e9) return `${(n / 1e9).toFixed(2)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(2)}M`;
  if (n >= 1e3) return `${(n / 1e3).toFixed(1)}K`;
  return n >= 1 ? n.toFixed(2) : n.toPrecision(3);
}

function price(value) {
  if (value === null || value === undefined) return "—";
  const n = Number(value);
  if (n >= 1) return `$${n.toFixed(4)}`;
  if (n >= .0001) return `$${n.toFixed(6)}`;
  return `$${n.toExponential(2)}`;
}

function held(seconds) {
  if (seconds === null || seconds === undefined) return "—";
  const n = Number(seconds);
  if (n < 60) return `${Math.round(n)}s`;
  if (n < 3600) return `${Math.floor(n / 60)}m${String(Math.round(n % 60)).padStart(2, "0")}s`;
  if (n < 86400) return `${(n / 3600).toFixed(1)}h`;
  return `${(n / 86400).toFixed(1)}d`;
}

const displayTime = (seconds = Date.now() / 1000) => window.desktopPreferences.formatDate(seconds * 1000, { timeOnly: true });
const displayStamp = (seconds) => window.desktopPreferences.formatDate(seconds * 1000);
const profitClass = (value) => value === null || value === undefined ? "flat" : Number(value) > .005 ? "up" : Number(value) < -.005 ? "down" : "flat";
const dexUrl = (token) => `https://dexscreener.com/robinhood/${token}`;
const fomoUrl = (handle) => `https://fomo.family/profile/${encodeURIComponent(handle)}`;
const scanTx = (tx) => `https://robinhoodchain.blockscout.com/tx/${tx}`;
const scanAddress = (address) => `https://robinhoodchain.blockscout.com/address/${address}`;
const observedHistory = () => state.data.status?.datasets?.analytics === "observed-history";
const winRate = (value) => typeof value === "number" && Number.isFinite(value) ? `${Math.round(value * 100)}%` : "—";
function profileLink(record) {
  if (record.origin === 'rhtrenches-public') return externalLink(fomoUrl(record.handle), `@${record.handle}`, `fomo.family/profile/${record.handle}`);
  if (record.profile_url) return externalLink(record.profile_url, "profile");
  if (observedHistory() || record.origin === "live-rpc") {
    const address = record.address || record.wallet;
    return address ? externalLink(scanAddress(address), "wallet", `${address.slice(0, 8)}…${address.slice(-4)}`) : make("span", "dim", "—");
  }
  return externalLink(fomoUrl(record.handle), "fomo");
}

function externalLink(href, shortText, longText = href) {
  const link = make("a");
  link.href = href;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  link.title = href;
  append(link, make("span", "full-link", longText), make("span", "short-link", shortText));
  return link;
}

function cell(className, ...contents) {
  return append(make("td", className), ...contents);
}

function clickableTrader(handle) {
  const node = make("span", "clickable", handle);
  node.tabIndex = 0;
  node.role = "button";
  node.addEventListener("click", () => openTrader(handle));
  node.addEventListener("keydown", (event) => {
    if (event.key === "Enter" || event.key === " ") openTrader(handle);
  });
  return node;
}

const WINDOW_LIMITS = { "1h": 45, "24h": 150, "7d": 220, "30d": 300, all: 400 };
const WINDOW_SECONDS = { "1h": 3600, "24h": 86400, "7d": 7 * 86400, "30d": 30 * 86400 };

// Returns the capped view AND the true counts, so the table can say how much it
// is not showing instead of presenting a slice as the whole.
const MIN_USD_STEPS = [0, 10_000, 100_000, 1_000_000];
const LARGE_FLOOR = 10_000;

const usdStepLabel = (value) => {
  if (!value) return "off";
  if (value >= 1_000_000) return `$${value / 1_000_000}M`;
  if (value >= 1_000) return `$${value / 1_000}k`;
  return `$${value}`;
};

function windowedFills() {
  // At ~91 trades/second the 500-row tape holds about six seconds, so a large
  // floor applied to it would almost always be empty. Above the server's
  // large-trade floor, read the buffer that retains minutes instead.
  const external = window.tapeSource.isReference();
  const useLarge = !external && state.minUsd >= LARGE_FLOOR && (state.data.large || []).length > 0;
  const source = external ? window.tapeSource.rows() : useLarge ? state.data.large : state.data.tape;
  const held = (source || []).length;
  let rows = source || [];
  const snapshot = !external && state.data.status?.datasets?.tape === "snapshot";
  const end = snapshot ? (state.data.status.snapshot_ts ?? state.snapshotTs) : Math.floor(Date.now() / 1000);
  const duration = WINDOW_SECONDS[state.window];
  if (duration) rows = rows.filter((fill) => Number.isFinite(fill.ts) && fill.ts >= end - duration && fill.ts <= end);
  if (!state.stocks) rows = rows.filter((fill) => !fill.is_stock);
  rows = rows.filter(window.tapeControls.passes);
  if (state.minUsd > 0) rows = rows.filter((fill) => (fill.usd ?? 0) >= state.minUsd);
  if (state.filter) {
    const query = state.filter.toLowerCase();
    rows = rows.filter((fill) => `${fill.handle} ${fill.symbol}`.toLowerCase().includes(query));
  }
  const matched = rows.length;
  const limit = WINDOW_LIMITS[state.window];
  const view = rows.slice(0, limit);
  view.matched = matched;
  view.held = held;
  view.limit = limit;
  view.large = useLarge;
  view.snapshot = snapshot;
  view.external = external;
  return view;
}

const BROWSER_OBSERVATION_LIMIT = 30_000;
function rememberBrowserObservation(fill) {
  if (!fill?.id || state.observationIds.has(fill.id)) return;
  state.observationIds.add(fill.id);
  state.observationRows.push({ id: fill.id, block: fill.block, ts: fill.ts, side: fill.side,
    usd: fill.usd, is_stock: fill.is_stock, symbol: fill.symbol, handle: fill.handle,
    mcap: fill.mcap, flags: fill.flags, label_evidence: fill.label_evidence, origin: fill.origin });
  if (state.observationRows.length > BROWSER_OBSERVATION_LIMIT) {
    for (const old of state.observationRows.splice(0, 1000)) state.observationIds.delete(old.id);
  }
}

function filteredLandscapeRows(source) {
  let rows = source || [];
  if (!state.stocks) rows = rows.filter((fill) => !fill.is_stock);
  rows = rows.filter(window.tapeControls.passes);
  if (state.minUsd > 0) rows = rows.filter((fill) => (fill.usd ?? 0) >= state.minUsd);
  if (state.filter) {
    const query = state.filter.toLowerCase();
    rows = rows.filter((fill) => `${fill.handle} ${fill.symbol}`.toLowerCase().includes(query));
  }
  return rows;
}

function fillRow(fill, fresh = false) {
  const notReal = window.tapePresentation.isNotReal(fill);
  const tier = notReal ? "" : fill.usd >= 5000 ? "whale" : fill.usd >= 1000 ? "large" : "";
  const row = make("tr", `${fill.side} ${tier}${notReal ? " not-real" : ""}${fresh && !notReal ? " fresh" : ""}`.trim());
  append(row,
    cell("dim", displayTime(fill.ts)),
    cell("side", fill.side === "buy" ? "BUY" : "SELL"),
  );
  const symbol = cell();
  const dupe = fill.symbol_collision || collidingTokens.has(fill.token);
  const shadows = fill.shadows_issuer || shadowTokens.has(fill.token);
  append(symbol, symbolLink(fill.token, fill.symbol, {
    ignoreCollision: fill.origin === 'rhtrenches-public',
    pairUrl: fill.pair_url,
    shadows,
    tag: dupe ? (fill.symbol_tag || tagFor(fill.token)) : null,
    peers: fill.symbol_peers || 0,
  }));
  window.tapePresentation.appendTags(symbol, fill);
  append(row, symbol);
  const transaction = externalLink(scanTx(fill.tx), "tx", `${String(fill.tx).slice(0, 10)}…${String(fill.tx).slice(-4)}`);
  const settlement = [];
  if (fill.flags?.includes("NATIVE")) settlement.push("Settlement involved the chain’s native currency, wrapped or reconstructed from the swap delta.");
  if (fill.flags?.includes("NETTED")) settlement.push("A settlement transfer covered multiple swaps; this amount uses the individual swap delta before any hook fee.");
  transaction.title = [fill.tx, ...settlement].join(" · ");
  transaction.setAttribute("aria-label", `View transaction ${transaction.title}`);
  const estimated = fill.priced && !["cash_leg", "anchor"].includes(fill.priced);
  append(row,
    cell("num size", fill.usd == null ? "—" : `${estimated ? "~" : ""}${usd(fill.usd, false)}`),
    cell("num dim mobile-hide", price(fill.price)),
    cell("num dim mobile-hide", usd(fill.mcap)),
    cell("num dim mobile-hide", tokenCount(fill.amount)),
    cell("", fill.origin === 'rhtrenches-public' ? externalLink(fomoUrl(fill.handle), fill.handle, fill.handle) : fill.tracked === false ? make("span", "dim", fill.handle) : clickableTrader(fill.handle)),
    cell("num dim mobile-hide", count(fill.followers)),
    cell("url-cell", profileLink(fill)),
    cell("url-cell", externalLink(dexUrl(fill.token), "dex", `dexscreener.com/robinhood/${String(fill.token).slice(0, 10)}…${String(fill.token).slice(-4)}`)),
    cell("", window.tapePresentation.copyContract(fill.token)),
    cell("url-cell mobile-hide", transaction),
  );
  return row;
}

function dataMode() {
  const datasets = state.data.status?.datasets;
  if (observedHistory() && datasets?.chain_head !== "live") return "retained observations · head unavailable";
  if (datasets?.chain_head !== "live") return "offline snapshot";
  if (datasets.tape.startsWith("sampled")) return "live head · sampled trades";
  if (datasets.tape.startsWith("live")) return "live head · live trades";
  return "live head · snapshot tape";
}

// The free public RPC cannot be polled fast enough to see every block, so the
// share of blocks actually indexed is rendered rather than implied.
function coverageNote() {
  const sampling = state.data.status?.sampling;
  if (observedHistory()) return `${count(state.data.status?.capture?.full_logs_blocks)} full blocks retained · incomplete history`;
  if (!sampling || sampling.blocks_seen === 0) return "";
  const throttled = sampling.rate_limited > 0 ? ` · throttled ${sampling.rate_limited}x` : "";
  if (sampling.exhaustive) {
    // Nothing is being skipped, so report throughput rather than a sample rate.
    return `${sampling.logs_received.toLocaleString()} logs · ${sampling.stream_blocks.toLocaleString()} blocks${throttled}`;
  }
  const pct = sampling.coverage === null ? "—" : `${(sampling.coverage * 100).toFixed(1)}%`;
  return `${sampling.blocks_indexed.toLocaleString()}/${sampling.blocks_seen.toLocaleString()} blocks (${pct})${throttled}`;
}

// How much of the sampled flow carried a USD price, and from how many tokens.
function pricingNote() {
  const pricing = state.data.status?.pricing;
  if (!pricing || !pricing.trades_indexed) return "";
  const share = (pricing.trades_priced / pricing.trades_indexed) * 100;
  const by = pricing.priced_by || {};
  const estimated = by.derived ? ` · ${((by.derived / pricing.trades_indexed) * 100).toFixed(0)}% estimated` : "";
  return `${pricing.trades_priced.toLocaleString()}/${pricing.trades_indexed.toLocaleString()} priced (${share.toFixed(0)}%)${estimated} · ${pricing.priced_tokens} tokens`;
}

let tapeRenderQueued = false;
let sessionRenderQueued = false;

// Coalesce on a timer rather than requestAnimationFrame: rAF is paused whenever
// the page is not being painted (a hidden panel, a background tab), which left
// the queued flag set and stalled the tape until the next repaint. A timer keeps
// firing, so the tape stays correct wherever it is embedded. 100ms is well under
// the eye's threshold for a scrolling tape and caps a 40-fill block burst at one
// rebuild instead of forty.
const RENDER_COALESCE_MS = 100;

function scheduleTapeRender() {
  if (tapeRenderQueued) return;
  tapeRenderQueued = true;
  setTimeout(() => {
    tapeRenderQueued = false;
    renderTape();
    renderMemeBoard();
    if (state.tab === "pulse") renderTab();
  }, RENDER_COALESCE_MS);
}

function scheduleSessionRender() {
  if (sessionRenderQueued) return;
  sessionRenderQueued = true;
  setTimeout(() => {
    sessionRenderQueued = false;
    renderSession();
  }, RENDER_COALESCE_MS);
}

function renderTape() {
  const body = $("tape-body");
  body.replaceChildren();
  const rows = windowedFills();
  renderTapeLandscape(rows);
  if (!rows.length) {
    append(body, append(make("tr"), cell("flat", rows.held
      ? `no rows match this filter — ${rows.held.toLocaleString()} held`
      : "nothing in view")));
    renderTapeCount(rows);
    return;
  }
  const fragment = document.createDocumentFragment();
  rows.forEach((fill) => fragment.append(fillRow(fill)));
  body.append(fragment);
  renderTapeCount(rows);
  if (state.follow && $("tape-scroll").scrollTop < 40) $("tape-scroll").scrollTop = 0;
}

const LANDSCAPE_BUCKETS = 24;
const landscapeClock = new Intl.DateTimeFormat('en-US', {
  timeZone: 'America/New_York', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit',
});
const landscapeHoverClock = new Intl.DateTimeFormat('en-US', {
  timeZone: 'America/New_York', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', timeZoneName: 'short',
});
const landscapeHoverSecondClock = new Intl.DateTimeFormat('en-US', {
  timeZone: 'America/New_York', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', second: '2-digit', timeZoneName: 'short',
});
function landscapeAxis(now) {
  const step = LANDSCAPE_RANGE_SECONDS[state.landscapeRange];
  const last = Math.floor(now / step) * step + step;
  return { first: last - LANDSCAPE_BUCKETS * step, last, step };
}
function landscapeIntervalTime(first, last, index) {
  const clock = last - first < 3600 ? landscapeHoverSecondClock : landscapeHoverClock;
  if (first === last) return clock.format(first * 1000);
  const start = first + (last - first) * index / LANDSCAPE_BUCKETS;
  const end = first + (last - first) * (index + 1) / LANDSCAPE_BUCKETS;
  return `${clock.format(Math.floor(start) * 1000)} – ${clock.format(Math.ceil(end) * 1000)}`;
}
const landscapeInteraction = { bins: [], first: null, last: null, source: '', index: null };
function showLandscapeInterval(index) {
  const tooltip = $('landscape-tooltip');
  const { bins, first, last, source } = landscapeInteraction;
  if (!tooltip || first == null || last == null || !bins[index]) return;
  landscapeInteraction.index = index;
  const time = landscapeIntervalTime(first, last, index);
  const buy = usd(bins[index].buy), sell = usd(bins[index].sell);
  const delta = signed(bins[index].buy - bins[index].sell);
  const label = `${time}. Observed buy volume ${buy}. Observed sell volume ${sell}. Delta ${delta}. ${source}.`;
  if (tooltip.dataset.label !== label) {
    tooltip.dataset.label = label;
    tooltip.replaceChildren(
      make('strong', '', time),
      make('div', 'buy', `BUY ${buy}`),
      make('div', 'sell', `SELL ${sell}`),
      make('div', bins[index].buy >= bins[index].sell ? 'buy' : 'sell', `DELTA ${delta}`),
      make('div', '', source),
    );
  }
  tooltip.style.left = `${Math.max(12, Math.min(88, (index + .5) / LANDSCAPE_BUCKETS * 100))}%`;
  tooltip.hidden = false;
}
function hideLandscapeInterval() {
  landscapeInteraction.index = null;
  $('landscape-tooltip').hidden = true;
}
function ensureLandscapeHitZones() {
  const group = $('landscape-hit-zones');
  if (group.childElementCount) return;
  for (let index = 0; index < LANDSCAPE_BUCKETS; index++) {
    const zone = document.createElementNS('http://www.w3.org/2000/svg', 'rect');
    zone.setAttribute('class', 'landscape-hit-zone');
    zone.setAttribute('x', String(index * 680 / LANDSCAPE_BUCKETS));
    zone.setAttribute('y', '0');
    zone.setAttribute('width', String(680 / LANDSCAPE_BUCKETS));
    zone.setAttribute('height', '264');
    zone.setAttribute('tabindex', '0');
    zone.setAttribute('role', 'img');
    zone.addEventListener('pointerenter', () => showLandscapeInterval(index));
    zone.addEventListener('pointermove', () => showLandscapeInterval(index));
    zone.addEventListener('focus', () => showLandscapeInterval(index));
    zone.addEventListener('blur', hideLandscapeInterval);
    group.append(zone);
  }
  $('landscape-svg').addEventListener('pointerleave', hideLandscapeInterval);
}
// Every poller bounds its request, so a hung connection cannot leave a
// pending/busy flag set and stop that poller for the rest of the session.
const POLL_TIMEOUT_MS = 15_000;
const pollSignal = () => AbortSignal.timeout(POLL_TIMEOUT_MS);
const pollError = (error, label) => error?.name === 'TimeoutError' || error?.name === 'AbortError' ? `${label} timed out` : error.message;
// Writes only when the text changes so an assistive-technology live region is
// not re-announced by a timer that recomputes the same sentence.
const setTextIfChanged = (node, text) => { if (node && node.textContent !== text) node.textContent = text; };
const tapeObservation = { key: null, data: null, fetchedAt: 0, pending: false, timer: null, error: null };
function observationKey() {
  return JSON.stringify({ range: state.landscapeRange, stocks: state.stocks, filter: state.filter,
    ...window.tapeControls.values() });
}
function scheduleTapeObservation() {
  if (!state.data.status) return;
  if (state.feed.mode === 'fixture' || window.tapeSource.isReference() || state.data.status?.datasets?.tape === 'snapshot') return;
  if (state.data.status?.capture?.backend === 'disabled') return;
  const key = observationKey();
  if (tapeObservation.pending || tapeObservation.timer || key === tapeObservation.key && Date.now() - tapeObservation.fetchedAt < 15_000) return;
  tapeObservation.timer = setTimeout(async () => {
    tapeObservation.timer = null;
    const wanted = observationKey();
    const filters = JSON.parse(wanted);
    const params = new URLSearchParams({ range: filters.range, stocks: filters.stocks ? '1' : '0',
      side: filters.side, clean: filters.clean ? '1' : '0', filter: filters.filter });
    for (const name of ['minUsd', 'maxUsd', 'minMcap']) if (filters[name] != null) params.set(name, filters[name]);
    tapeObservation.pending = true;
    try {
      const response = await fetch(`/api/tape-observation?${params}`, { cache: 'no-store', signal: pollSignal() });
      const result = await response.json();
      if (!response.ok) throw new Error(response.status === 404 ? 'local server does not support saved capture' : result.error || `capture request failed (${response.status})`);
      if (wanted === observationKey()) {
        tapeObservation.key = wanted;
        tapeObservation.data = result;
        tapeObservation.error = null;
        tapeObservation.fetchedAt = Date.now();
        renderTapeLandscape(windowedFills());
      }
    } catch (error) {
      tapeObservation.key = wanted;
      tapeObservation.data = null;
      tapeObservation.error = pollError(error, 'capture request');
      tapeObservation.fetchedAt = Date.now();
      if (wanted === observationKey()) renderTapeLandscape(windowedFills());
    } finally {
      tapeObservation.pending = false;
      if (wanted !== observationKey()) scheduleTapeObservation();
    }
  }, 250);
}

function renderTapeLandscape(rows) {
  const target = $('tape-landscape-scope');
  if (!target) return;
  scheduleTapeObservation();
  const captured = !rows.external && !rows.snapshot && tapeObservation.key === observationKey() ? tapeObservation.data : null;
  const liveNewest = state.data.tape?.[0]?.ts || 0;
  const observation = captured && captured.sample_newest >= liveNewest - 120 ? captured : null;
  const now = rows.snapshot ? (state.data.status?.snapshot_ts ?? state.snapshotTs) : Math.floor(Date.now() / 1000);
  const axis = observation ? { first: observation.first, last: observation.last, step: observation.bucket_seconds } : landscapeAxis(now);
  const sourceRows = rows.external ? window.tapeSource.rows() : rows.snapshot ? state.data.tape : state.observationRows;
  const chartRows = observation ? [] : filteredLandscapeRows(sourceRows).filter((fill) =>
    Number.isFinite(fill.ts) && fill.ts >= axis.first && fill.ts < axis.last && fill.ts <= now);
  const browserRows = !rows.external && !rows.snapshot && !observation;
  const browserOldest = browserRows ? state.observationRows.reduce((oldest, fill) =>
    Number.isFinite(fill.ts) ? Math.min(oldest, fill.ts) : oldest, Infinity) : Infinity;
  const partialBrowserRange = browserRows && browserOldest > axis.first;
  const source = rows.external ? 'tracked-trader feed' : rows.snapshot ? 'captured chain snapshot' : observation ? 'canonical local capture' : 'browser-session chain sample';
  const deltaMode = state.landscapeMode === 'delta';
  $('landscape-chart-title').textContent = deltaMode ? 'BUY − SELL DELTA BY CLOCK INTERVAL' : 'BUY / SELL VOLUME BY CLOCK INTERVAL';
  $('landscape-range').value = state.landscapeRange;
  $('landscape-legend').innerHTML = deltaMode ? '<i class="buy"></i> net buying <i class="sell"></i> net selling' : '<i class="buy"></i> buys <i class="sell"></i> sells';
  document.querySelectorAll('[data-landscape-mode]').forEach((button) => {
    const selected = button.dataset.landscapeMode === state.landscapeMode;
    button.classList.toggle('is-on', selected);
    button.setAttribute('aria-pressed', String(selected));
  });
  target.textContent = observation
    ? `${source} · ${observation.matched.toLocaleString()} matching in ${state.landscapeRange} chart · latest ${observation.sampled.toLocaleString()} captured fills checked`
    : `${source}${partialBrowserRange ? ' · incomplete chart range' : ''} · ${chartRows.length.toLocaleString()} matching in ${state.landscapeRange} chart · ${(sourceRows?.length || 0).toLocaleString()} held`;

  const real = observation ? [] : chartRows.filter((fill) => !window.tapePresentation.isNotReal(fill));
  const priced = observation ? [] : real.filter((fill) => (fill.side === 'buy' || fill.side === 'sell')
    && fill.usd != null && Number.isFinite(Number(fill.usd)) && Number(fill.usd) >= 0
    && Number.isFinite(Number(fill.ts)));
  const pricedCount = observation ? observation.priced : priced.length;
  const excluded = observation ? observation.excluded : chartRows.length - real.length;
  const unpriced = observation ? observation.unpriced : real.length - priced.length;
  const foot = [`${pricedCount.toLocaleString()} priced trade${pricedCount === 1 ? '' : 's'} plotted`];
  if (unpriced) foot.push(`${unpriced.toLocaleString()} without usable USD/time excluded`);
  if (excluded) foot.push(`${excluded.toLocaleString()} source-classified non-trade row${excluded === 1 ? '' : 's'} excluded`);
  if (observation) {
    foot.push(`latest ${observation.sampled.toLocaleString()} canonical captured fills sampled; earlier fills may exist`);
    foot.push(`capture calculated ${displayTime(observation.generated_at)}`);
    if (observation.sample_oldest != null && observation.sample_oldest > axis.first) foot.push('capture sample starts after chart range began');
  } else if (browserRows) {
    foot.push(`browser session, seeded with up to 500 initial tape rows; last ${BROWSER_OBSERVATION_LIMIT.toLocaleString()} fills retained while this page stays open`);
    if (Number.isFinite(browserOldest) && partialBrowserRange) foot.push('browser sample starts after chart range began');
    if (state.observationRows.length >= BROWSER_OBSERVATION_LIMIT) foot.push('browser row cap reached; earlier chart intervals may be incomplete');
    if (state.observationGaps) foot.push(`${state.observationGaps} browser feed reconnect${state.observationGaps === 1 ? '' : 's'}; up to 500 recent rows recovered per reconnect, older gaps may remain`);
    if (state.observationRecoveryError) foot.push(`recent tape recovery failed: ${state.observationRecoveryError}`);
    const dropped = state.data.status?.sampling?.fills_dropped || 0;
    if (dropped) foot.push(`${count(dropped)} fill deliveries dropped by the indexer since start`);
    const truncated = state.data.status?.sampling?.truncated_blocks || 0;
    if (truncated) foot.push(`${count(truncated)} blocks had more logs than the indexer retained`);
  }
  if (!observation && !rows.external && !rows.snapshot) {
    if (state.data.status?.capture?.backend === 'disabled') foot.push('persistent capture is off; this session resets on reload');
    if (captured && liveNewest > captured.sample_newest + 120) foot.push('longer capture is behind the live tape');
    if (state.data.status?.capture?.backend !== 'disabled' && tapeObservation.error) foot.push(`longer capture unavailable: ${tapeObservation.error}`);
  }
  foot.push(rows.external ? 'source buy/sell labels are supplied by rhtrenches.com' : 'sampled swap legs, not verified wallet demand');
  foot.push('clock intervals use chain timestamps; delayed fills or reorgs can revise a past interval');
  foot.push('chart range is separate from the tape table window');
  foot.push('buy minus sell USD is not profit');
  if (deltaMode) foot.push('delta above zero means buy volume exceeded sell volume in that interval');
  foot.push('empty intervals mean no retained observation, not no market activity');
  $('landscape-foot').textContent = foot.join(' · ');

  const buy = observation ? observation.buy : priced.filter((fill) => fill.side === 'buy').reduce((sum, fill) => sum + Number(fill.usd), 0);
  const sell = observation ? observation.sell : priced.filter((fill) => fill.side === 'sell').reduce((sum, fill) => sum + Number(fill.usd), 0);
  $('landscape-net').textContent = pricedCount ? signed(buy - sell) : '—';
  $('landscape-net').className = pricedCount ? buy >= sell ? 'landscape-positive' : 'landscape-negative' : '';
  $('landscape-bought').textContent = pricedCount ? usd(buy) : '—';
  $('landscape-sold').textContent = pricedCount ? usd(sell) : '—';
  $('landscape-priced').textContent = pricedCount ? count(pricedCount) : '—';

  const bins = observation ? observation.bins : Array.from({ length: LANDSCAPE_BUCKETS }, () => ({ buy: 0, sell: 0 }));
  const first = axis.first;
  const last = axis.last;
  for (const fill of observation ? [] : priced) {
    const index = Math.floor((fill.ts - first) / axis.step);
    bins[index][fill.side] += Number(fill.usd);
  }
  const displayBins = deltaMode ? bins.map((bin) => ({ buy: Math.max(0, bin.buy - bin.sell), sell: Math.max(0, bin.sell - bin.buy) })) : bins;
  const rawPeak = Math.max(1, ...displayBins.flatMap((bin) => [bin.buy, bin.sell]));
  const magnitude = 10 ** Math.floor(Math.log10(rawPeak));
  const scaledPeak = rawPeak / magnitude;
  const peak = (scaledPeak <= 1 ? 1 : scaledPeak <= 2 ? 2 : scaledPeak <= 5 ? 5 : 10) * magnitude;
  ensureLandscapeHitZones();
  landscapeInteraction.bins = bins;
  landscapeInteraction.first = first;
  landscapeInteraction.last = last;
  landscapeInteraction.source = observation ? 'canonical local capture' : browserRows ? 'browser-session sample' : source;
  for (const [index, zone] of [...$('landscape-hit-zones').children].entries()) {
    const label = `${landscapeIntervalTime(first, last, index)}: ${usd(bins[index].buy)} bought, ${usd(bins[index].sell)} sold, delta ${signed(bins[index].buy - bins[index].sell)}; ${landscapeInteraction.source}`;
    zone.setAttribute('aria-label', label);
    zone.setAttribute('aria-disabled', String(!pricedCount));
  }
  if (landscapeInteraction.index !== null) {
    if (pricedCount) showLandscapeInterval(landscapeInteraction.index); else hideLandscapeInterval();
  }
  const area = (side, direction) => {
    let path = 'M0 132';
    bins.forEach((bin, index) => {
      const y = 132 + direction * (displayBins[index][side] / peak) * 112;
      const start = index * 680 / LANDSCAPE_BUCKETS;
      const end = (index + 1) * 680 / LANDSCAPE_BUCKETS;
      path += ` L${start.toFixed(1)} ${y.toFixed(1)} L${end.toFixed(1)} ${y.toFixed(1)}`;
    });
    return `${path} L680 132 Z`;
  };
  $('landscape-buy-area').setAttribute('d', pricedCount ? area('buy', -1) : '');
  $('landscape-sell-area').setAttribute('d', pricedCount ? area('sell', 1) : '');
  $('landscape-empty').hidden = pricedCount > 0;
  $('landscape-empty').textContent = 'No priced trades observed in this chart range';
  $('landscape-svg').setAttribute('aria-label', pricedCount
    ? `${observation ? 'Captured sample' : 'Retained tape'} ${deltaMode ? 'buy minus sell delta' : 'buy and sell volume'} in 24 equal-time buckets. ${usd(buy)} bought and ${usd(sell)} sold from ${landscapeClock.format(first * 1000)} to ${landscapeClock.format(last * 1000)} Eastern time.`
    : 'No priced tape observations in this view');
  $('landscape-from').textContent = `FROM ${landscapeClock.format(first * 1000)}`;
  $('landscape-to').textContent = `TO ${landscapeClock.format(last * 1000)}`;
  $('landscape-span').textContent = `${state.landscapeRange.toUpperCase()} CHART RANGE`;

  const sizes = [
    { label: '< $100', min: 0, max: 100 },
    { label: '$100–1k', min: 100, max: 1000 },
    { label: '$1k–10k', min: 1000, max: 10000 },
    { label: '$10k+', min: 10000, max: Infinity },
  ];
  const distribution = observation ? sizes.map((size, index) => ({ ...size, ...observation.sizes[index] })) : sizes.map((size) => ({ ...size,
    buys: priced.filter((fill) => fill.side === 'buy' && Number(fill.usd) >= size.min && Number(fill.usd) < size.max).length,
    sells: priced.filter((fill) => fill.side === 'sell' && Number(fill.usd) >= size.min && Number(fill.usd) < size.max).length,
  }));
  const maxCount = Math.max(1, ...distribution.map((size) => size.buys + size.sells));
  const container = $('landscape-size-bins');
  const fragment = document.createDocumentFragment();
  for (const size of distribution) {
    const row = make('div', 'tape-landscape-bin');
    const head = make('div', 'tape-landscape-bin-head');
    append(head, make('span', '', size.label), make('strong', '', `${size.buys + size.sells}`));
    const track = make('div', 'tape-landscape-bin-track');
    const buyBar = make('span', 'tape-landscape-bin-buy');
    const sellBar = make('span', 'tape-landscape-bin-sell');
    buyBar.style.width = `${size.buys / maxCount * 100}%`;
    sellBar.style.width = `${size.sells / maxCount * 100}%`;
    track.title = `${size.label}: ${size.buys} buys, ${size.sells} sells`;
    append(track, buyBar, sellBar);
    append(row, head, track);
    fragment.append(row);
  }
  container.replaceChildren(fragment);
}

// "showing X of Y": a capped table must never imply the cap is the total.
function renderTapeCount(rows) {
  const node = $("tape-count");
  if (!node) return;
  const parts = [`showing ${rows.length.toLocaleString()} of ${rows.matched.toLocaleString()}`];
  parts.push(state.window === "all" ? "all retained rows" : `${state.window} ending ${rows.snapshot ? "at capture time" : "now"}`);
  parts.push("retained sample, not complete window history");
  if (state.minUsd > 0) {
    parts.push(`≥ ${usdStepLabel(state.minUsd)} of ${rows.held.toLocaleString()} held`);
    if (rows.large) {
      const oldest = state.data.status?.large_trades?.oldest_ts;
      const span = oldest ? held(Math.max(0, Math.floor(Date.now() / 1000) - oldest)) : null;
      parts.push(`large-trade buffer${span ? `, last ${span}` : ""}`);
    }
  }
  else if (state.filter && rows.matched !== rows.held) parts.push(`matched from ${rows.held.toLocaleString()} held`);
  if (!rows.external && state.rate.perSecond > 0) {
    parts.push(`chain is producing ${state.rate.perSecond.toFixed(0)} trades/s — the tape holds ${(500 / state.rate.perSecond).toFixed(0)}s`);
  }
  const truncated = !rows.external && state.data.status?.sampling?.truncated_blocks;
  if (truncated) {
    parts.push(`${truncated.toLocaleString()} block${truncated === 1 ? "" : "s"} held more trades than were kept`);
  }
  node.textContent = parts.join(" · ");
  node.classList.toggle("is-capped", rows.length < rows.matched);
}

function renderClosed() {
  const body = $("closed-body");
  body.replaceChildren();
  const fragment = document.createDocumentFragment();
  const all = state.data.closed || [];
  const displayed = observedHistory() ? all.slice(0, 300) : all;
  if (observedHistory()) $("closed-note").textContent = `Confirmed sales · showing ${displayed.length} of ${count(state.data.overview?.closed_trades ?? all.length)} · matched observed purchase cost · unknown cost stays blank`;
  displayed.forEach((trade) => {
    const row = make("tr", typeof trade.pnl_usd === "number" ? trade.pnl_usd >= 0 ? "buy" : "sell" : "");
    if (trade.coverage) row.title = `Observed FIFO cost: ${trade.coverage.cost}. Proceeds: ${trade.coverage.proceeds}. Gas, transfers and prior inventory are excluded.`;
    append(row,
      cell("dim", displayStamp(trade.closed_ts)),
      cell("", clickableTrader(trade.handle)),
      cell("num dim mobile-hide", count(trade.followers)),
      cell("", make("span", "symbol", trade.symbol || "?")),
      cell("num dim mobile-hide", usd(trade.cost_sold)),
      cell("num dim mobile-hide", usd(trade.proceeds_usd)),
      cell(`num ${profitClass(trade.pnl_usd)}`, signed(trade.pnl_usd)),
      cell(`num ${profitClass(trade.pnl_pct)}`, pct(trade.pnl_pct)),
      cell("num dim", held(trade.hold_seconds)),
      cell("num dim mobile-hide", `${trade.buys}B/${trade.sells}S`),
      cell("url-cell", profileLink(trade)),
      cell("url-cell", externalLink(dexUrl(trade.token), "dex")),
    );
    fragment.append(row);
  });
  body.append(fragment);
  if (!body.children.length && observedHistory()) append(body, append(make("tr"), cell("dim", "No confirmed sales with verified wallet settlement yet. See Data coverage for exclusions.")));
}

function renderTraders() {
  const body = $("traders-body");
  body.replaceChildren();
  let rows = [...(state.data.traders || [])];
  if (state.activeOnly) rows = rows.filter((trader) => trader.fills > 0);
  rows.sort((a, b) => (b[state.sort] ?? -Infinity) - (a[state.sort] ?? -Infinity));
  if (observedHistory()) {
    rows = rows.slice(0, 300);
    $("traders-note").textContent = `Showing ${rows.length} of ${count(state.data.overview?.active_traders ?? state.data.traders.length)} observed wallets · confirmed settlements · total wallet returns unavailable`;
  }
  const fragment = document.createDocumentFragment();
  rows.forEach((trader, index) => {
    const row = make("tr");
    append(row,
      cell("num dim", index + 1),
      cell("", clickableTrader(trader.handle)),
      cell("num dim mobile-hide", count(trader.followers)),
      cell("num dim mobile-hide", count(trader.fills)),
      cell("num dim mobile-hide", usd(trader.volume)),
      cell(`num ${profitClass(trader.realized_pnl)}`, signed(trader.realized_pnl)),
      cell(`num ${profitClass(trader.unrealized_pnl)}`, signed(trader.unrealized_pnl)),
      cell(`num ${profitClass(trader.net_pnl)}`, signed(trader.net_pnl)),
      cell("num dim", winRate(trader.win_rate)),
      cell("num dim", trader.closed_trades || "—"),
      cell(`num mobile-hide ${profitClass(trader.best_trade)}`, signed(trader.best_trade)),
      cell(`num mobile-hide ${profitClass(trader.worst_trade)}`, signed(trader.worst_trade)),
      cell("dim mobile-hide", trader.address),
      cell("url-cell", profileLink(trader)),
      cell("url-cell mobile-hide", externalLink(scanAddress(trader.address), "scan")),
    );
    fragment.append(row);
  });
  body.append(fragment);
  if (!body.children.length && observedHistory()) append(body, append(make("tr"), cell("dim", "No qualifying wallet settlements in retained history yet.")));
}

function table(headers, rows) {
  const element = make("table", "terminal-table");
  const headerRow = make("tr");
  headers.forEach((header) => append(headerRow, make("th", header.num ? "num" : "", header.label)));
  append(element, append(make("thead"), headerRow));
  const body = make("tbody");
  for (const values of rows) {
    const row = make("tr");
    values.forEach((value, index) => append(row, cell(headers[index].num ? "num" : "", ...(Array.isArray(value) ? value : [value]))));
    append(body, row);
  }
  return append(element, body);
}

// Shared with the tape: a ticker claimed by more than one contract renders in
// the warning colour with the address tag that distinguishes it.
function tokenLabel(token, symbol, options = {}) {
  return symbolLink(token, symbol, options);
}

// The ticker is a link to the pair on dexscreener. A ticker claimed by more than
// one contract keeps its warning colour and address tag inside the link, so the
// thing you click and the thing that identifies the contract stay together.
function symbolLink(token, symbol, { pairUrl = null, shadows = false, tag = null, peers = 0, ignoreCollision = false } = {}) {
  const dupe = !ignoreCollision && (shadows || Boolean(tag) || collidingTokens.has(token));
  const link = make("a", "symbol-link");
  link.href = pairUrl || dexUrl(token);
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  link.title = `${symbol || token} — open the pair on dexscreener`;
  append(link, make("span", shadows ? "symbol shadow" : dupe ? "symbol dupe" : "symbol", symbol || String(token).slice(0, 10)));
  if (dupe) {
    // Several contracts answer to this ticker, so the address is the only thing
    // that tells them apart. The tag is grown server-side until it is unique
    // within the group.
    const suffix = make("span", "dupe-tag", `·${tag || tagFor(token)}`);
    suffix.title = `${symbol} is declared by ${peers ? peers + 1 : "more than one"} contracts — this one is ${token}`
      + (shadows ? "; another contract with this ticker carries the issuer naming convention" : "");
    append(link, suffix);
    link.title = suffix.title;
  }
  return link;
}

function renderTokens() {
  const reference = window.tapeSource.isReference();
  const tokens = reference ? window.tapeSource.tokens() : state.data.tokens || [];
  const headers = [
    { label: "TOKEN" }, { label: "SIGNALS" }, { label: "WALLETS THAT BOUGHT", num: true }, { label: reference ? "HOLDERS (SOURCE)" : "POSITIVE OBSERVED NET", num: true },
    { label: "SPENT", num: true }, { label: "TOOK OUT", num: true }, { label: "NET INTO IT", num: true },
    { label: "FIRST IN" }, { label: "PRICE SINCE FIRST BUY", num: true }, { label: "24H", num: true },
    { label: "POOL LIQUIDITY", num: true }, { label: "dexscreener" },
  ];
  const rows = window.tapeSource.isReference() ? window.tapeSource.rows() : (state.data.tape || []);
  const normalized = new Map();
  for (const row of rows) if (typeof row?.token === "string") {
    const key = row.token.toLowerCase();
    const matches = normalized.get(key) || [];
    matches.push(row); normalized.set(key, matches);
  }
  const signals = new Map(window.tapeSource.isReference()
    ? window.tapeSource.tokenSignals().map(entry => [entry.token.toLowerCase(), entry]) : []);
  const signalsFor = (token) => {
    const key = String(token).toLowerCase(), assessment = signals.get(key);
    const fills = normalized.get(key) || [];
    // Current provider booleans supersede old tape flags for these assessments.
    const legacy = assessment ? fills.map(fill => ({ ...fill,
      flags: (fill.flags || []).filter(flag => !['pool drained', 'potential honeypot', 'parked liquidity'].includes(flag)),
    })) : fills;
    return window.tapePresentation.tokenSignals(assessment ? [assessment, ...legacy] : legacy) || '—';
  };
  return table(headers, tokens.map((token) => [
    tokenLabel(token.token, token.symbol, { pairUrl: token.pair_url, ignoreCollision: reference }), signalsFor(token.token),
    count(token.buyers), count(token.holders), usd(token.usd_in), usd(token.usd_out),
    make("span", profitClass(token.net_usd), signed(token.net_usd)), token.first_buyer ? (reference ? externalLink(fomoUrl(token.first_buyer.handle), token.first_buyer.handle, token.first_buyer.handle) : clickableTrader(token.first_buyer.handle)) : "—",
    make("span", profitClass(token.since_first_buy_pct), pct(token.since_first_buy_pct)), make("span", profitClass(token.change24), pct(token.change24)),
    usd(token.liquidity), externalLink(dexUrl(token.token), "dex"),
  ]));
}

function renderFlow() {
  const headers = [
    { label: "TOKEN" }, { label: "BOUGHT FIRST BY" }, { label: "THEIR SIZE", num: true }, { label: "PILED IN AFTER", num: true },
    { label: "ORDER THEY BOUGHT" }, { label: "PRICE SINCE FIRST BUY", num: true }, { label: "TOTAL SPENT", num: true },
  ];
  const wrapper = make('div', 'trail-view');
  const form = make('form', 'trail-lookup');
  const input = make('input');
  input.type = 'text'; input.name = 'token'; input.placeholder = '0x token contract'; input.setAttribute('aria-label', 'Token contract address');
  input.value = state.trail.token || '';
  const submit = make('button', '', 'Open token trail'); submit.type = 'submit';
  form.addEventListener('submit', event => { event.preventDefault(); openTokenTrail(input.value); });
  append(form, input, submit);
  append(wrapper, form, make('p', 'trail-intro', 'Open a token to inspect locally verified wallet settlements. The ranking below may include provider activity outside the local evidence span.'));
  if (state.trail.token) append(wrapper, renderTokenTrail());
  append(wrapper, table(headers, (state.data.flow || []).map((item) => {
    const chain = make("span");
    append(chain, make("span", "first-buy", item.lead.handle));
    item.followers.slice(0, 6).forEach((follower) => append(chain, make("span", "dim", " → "), `${follower.handle} +${held(follower.lag_seconds)}`));
    if (item.followers.length > 6) append(chain, make("span", "dim", ` +${item.followers.length - 6} more`));
    return [
      [tokenLabel(item.token, item.symbol, { pairUrl: item.pair_url }), " ", trailButton(item.token), " ", externalLink(item.pair_url || dexUrl(item.token), "dex")],
      clickableTrader(item.lead.handle), usd(item.lead.usd), count(item.follower_count), chain,
      make("span", profitClass(item.since_lead_pct), pct(item.since_lead_pct)), usd(item.total_usd),
    ];
  })));
  return wrapper;
}

function trailButton(token) {
  const button = make('button', 'trail-open', 'trail');
  button.type = 'button';
  button.addEventListener('click', () => openTokenTrail(token));
  return button;
}

async function openTokenTrail(raw) {
  const token = String(raw).trim().toLowerCase();
  if (!/^0x[0-9a-f]{40}$/.test(token)) {
    state.trail = { token: raw, data: null, loading: false, error: 'Enter a 0x token contract with 40 hexadecimal characters.' };
    renderTab(); revealTokenTrail(); return;
  }
  state.trail = { token, data: null, loading: true, error: null };
  renderTab(); revealTokenTrail();
  try {
    const response = await fetch(`/api/token-trail/${token}`, { signal: pollSignal() });
    if (!response.ok) throw new Error(`Trail request failed (${response.status})`);
    const data = await response.json();
    if (state.trail.token !== token) return;
    state.trail = { token, data, loading: false, error: null };
  } catch (error) {
    if (state.trail.token !== token) return;
    state.trail = { token, data: null, loading: false, error: error.message };
  }
  if (state.tab === 'flow') renderTab();
}

function revealTokenTrail() {
  if (state.tab !== 'flow') return;
  const result = document.getElementById('token-trail-result');
  result?.focus({ preventScroll: true });
  result?.scrollIntoView({ block: 'start' });
}

function trailTimeline(data) {
  const section = make('section', 'trail-section');
  append(section, make('h4', '', 'Wallet lanes · observed settlements'));
  const from = data.coverage.from_ts, to = data.coverage.to_ts;
  const span = Math.max(1, (to ?? 0) - (from ?? 0));
  const events = [...data.events].reverse();
  for (const profile of data.profiles) {
    const lane = make('div', 'trail-lane');
    append(lane, externalLink(scanAddress(profile.wallet), `${profile.wallet.slice(0, 8)}…${profile.wallet.slice(-4)}`));
    const track = make('div', 'trail-track');
    for (const event of events.filter(row => row.wallet === profile.wallet)) {
      const dot = externalLink(scanTx(event.tx), '●');
      dot.className = `trail-dot ${event.side}`;
      dot.style.left = `${Math.max(1, Math.min(99, ((event.ts - from) / span) * 100))}%`;
      dot.title = `${event.side.toUpperCase()} · ${displayStamp(event.ts)} · ${event.amount_text || event.amount_raw} · block ${event.block}`;
      append(track, dot);
    }
    append(lane, track); append(section, lane);
  }
  append(section, make('p', 'trail-axis', from == null ? 'No events' : `${displayStamp(from)}  →  ${displayStamp(to)} · green buy / red sell · select a dot for the transaction`));
  return section;
}

function trailGraph(data) {
  const section = make('section', 'trail-section trail-graph');
  append(section, make('h4', '', 'Shared token history'));
  const strong = data.edges.filter(edge => edge.other_shared_tokens > 0);
  if (!strong.length) return append(section, make('p', 'dim', 'No other shared tokens among these wallets in retained verified settlements.'));
  for (const edge of strong.slice(0, 8)) {
    const row = make('div', 'trail-edge');
    append(row, externalLink(scanAddress(edge.left), `${edge.left.slice(0, 8)}…`), make('span', 'trail-edge-line', '━'),
      externalLink(scanAddress(edge.right), `${edge.right.slice(0, 8)}…`), make('strong', '', `${edge.other_shared_tokens} other shared ${edge.other_shared_tokens === 1 ? 'token' : 'tokens'}`));
    append(section, row);
  }
  return section;
}

function renderTokenTrail() {
  const section = make('section', 'token-trail');
  section.id = 'token-trail-result'; section.tabIndex = -1;
  section.setAttribute('aria-label', 'Selected token trail');
  if (state.trail.loading) { const status = make('p', 'dim', 'Loading retained evidence…'); status.setAttribute('role', 'status'); return append(section, status); }
  if (state.trail.error) { const error = make('p', 'trail-error', state.trail.error); error.setAttribute('role', 'alert'); return append(section, error); }
  const data = state.trail.data;
  if (!data) return section;
  append(section, append(make('div', 'trail-heading'), make('h3', '', `${data.symbol || 'Token'} · evidence trail`), externalLink(scanAddress(data.token), 'token contract')));
  const summary = make('p', 'trail-summary', data.summary.text); summary.setAttribute('role', 'status');
  append(section, summary);
  const coverage = data.coverage;
  append(section, make('p', 'trail-coverage', `${coverage.note} ${coverage.scanned} retained rows scanned${coverage.scan_capped ? ' (scan capped)' : ''}; ${coverage.token_events} verified token events${coverage.token_capped ? ' (profile capped)' : ''}. Showing ${data.profiles.length}/${coverage.wallet_count} wallets and ${data.events.length} ledger events${coverage.ledger_capped ? ' (ledger capped)' : ''}.${data.generated_at ? ` Calculated ${displayStamp(data.generated_at)}; server cache up to 15 seconds.` : ''}`));
  if (!data.events.length) return section;
  append(section, trailTimeline(data), trailGraph(data));
  const profiles = make('section', 'trail-section');
  append(profiles, make('h4', '', 'Calculated wallet profiles'));
  append(profiles, table([{label:'WALLET'}, {label:'BUYS / SELLS'}, {label:'TYPICAL ENTRY'}, {label:'MATCHED HOLD'}, {label:'REPEAT OVERLAP'}, {label:'OBSERVED CHANGE'}], data.profiles.map(row => [
    externalLink(scanAddress(row.wallet), `${row.wallet.slice(0, 8)}…${row.wallet.slice(-4)}`), `${row.buys} / ${row.sells}`,
    row.typical_entry_usd == null ? '—' : `${usd(row.typical_entry_usd)} est.`,
    row.median_observed_hold_seconds == null ? '—' : `${held(row.median_observed_hold_seconds)} · ${row.matched_sale_lots} matched lots`,
    `${row.repeat_overlap_tokens} other shared ${row.repeat_overlap_tokens === 1 ? 'token' : 'tokens'}`,
    `${row.observed_change_text == null ? `${row.observed_change_raw} raw units` : `${row.observed_change_text} ${row.symbol || 'token units'}`}${row.unmatched_sells ? ` · ${row.unmatched_sells} sells without an observed entry` : ''}`,
  ])));
  append(profiles, make('p', 'dim', 'Observed change is buys minus sells in this capture, not a current balance. Hold time uses only matched observed buy and sell lots.'));
  append(section, profiles);
  const ledger = make('section', 'trail-section');
  append(ledger, make('h4', '', 'Evidence ledger'));
  append(ledger, table([{label:'TIME'}, {label:'SIDE'}, {label:'WALLET'}, {label:'AMOUNT'}, {label:'USD EST.'}, {label:'BLOCK'}, {label:'TX'}, {label:'TOKEN'}, {label:'ATTRIBUTION'}], data.events.map(row => [
    displayStamp(row.ts), row.side.toUpperCase(), externalLink(scanAddress(row.wallet), `${row.wallet.slice(0, 8)}…`),
    row.amount_text || `${row.amount_raw} raw`, row.usd_estimate == null ? '—' : usd(row.usd_estimate),
    externalLink(`https://robinhoodchain.blockscout.com/block/${row.block}`, String(row.block)),
    externalLink(scanTx(row.tx), `${row.tx.slice(0, 10)}…`), externalLink(scanAddress(row.token), `${row.token.slice(0, 8)}…`),
    `${row.attribution_source} · ${row.canonicality}`,
  ])));
  append(section, ledger);
  return section;
}

function renderRadar() {
  const headers = [
    { label: "TOKEN" }, { label: "FIRST OBSERVED BUY", num: true }, { label: "BY" }, { label: "POOL AGE WHEN BOUGHT", num: true },
    { label: "WALLETS IN", num: true }, { label: "SPENT", num: true }, { label: "24H", num: true },
    { label: "POOL LIQUIDITY", num: true }, { label: "CHART" },
  ];
  const now = Math.floor(Date.now() / 1000);
  return table(headers, (state.data.radar || []).map((item) => [
    tokenLabel(item.token, item.symbol, { pairUrl: item.pair_url }), `${held(Math.max(0, now - item.first_ts))} ago`,
    item.first_buyer ? clickableTrader(item.first_buyer.handle) : "—", item.age_at_first_buy == null ? "pool not indexed yet" : held(item.age_at_first_buy),
    count(item.buyers), usd(item.usd_in), make("span", profitClass(item.change24), pct(item.change24)), usd(item.liquidity),
    externalLink(item.pair_url || dexUrl(item.token), "dex"),
  ]));
}

function pulseRankTable(id, title, rows, mode) {
  const card = make("section", `pulse-card pulse-${mode}`);
  card.id = id;
  append(card, make("h3", "", title));
  const headers = mode === "potential"
    ? [{ label: "#", num: true }, { label: "TOKEN" }, { label: "SCORE", num: true }, { label: "BOUGHT", num: true }, { label: "SOLD", num: true }, { label: "NET", num: true }, { label: "BUYERS", num: true }, { label: "BUYS", num: true }, { label: "LAST" }]
    : [{ label: "#", num: true }, { label: "TOKEN" }, { label: mode === "bought" ? "BOUGHT" : "SOLD", num: true }, { label: mode === "bought" ? "BUYS" : "SELLS", num: true }, { label: mode === "bought" ? "BUYERS" : "SELLERS", num: true }, { label: "OTHER SIDE", num: true }, { label: "NET", num: true }, { label: "LAST" }];
  const values = rows.map((entry, index) => {
    const label = tokenLabel(entry.token, entry.symbol, { pairUrl: entry.pairUrl, ignoreCollision: window.tapeSource.isReference() });
    if (mode === "potential") return [index + 1, label, `${entry.score}/100`, usd(entry.buyUsd), usd(entry.sellUsd), make("span", profitClass(entry.netUsd), signed(entry.netUsd)), count(entry.buyerCount), count(entry.buyTrades), displayTime(entry.lastTs)];
    const primary = mode === "bought" ? entry.buyUsd : entry.sellUsd;
    const trades = mode === "bought" ? entry.buyTrades : entry.sellTrades;
    const actors = mode === "bought" ? entry.buyerCount : entry.sellerCount;
    const other = mode === "bought" ? entry.sellUsd : entry.buyUsd;
    return [index + 1, label, usd(primary), count(trades), count(actors), usd(other), make("span", profitClass(entry.netUsd), signed(entry.netUsd)), displayTime(entry.lastTs)];
  });
  if (!values.length) append(card, make("p", "pulse-empty", "No qualifying priced trades in the retained 30-minute window."));
  else append(card, table(headers, values));
  return card;
}

function renderPulse() {
  const rows = window.tapeSource.isReference() ? window.tapeSource.rows() : state.data.tape || [];
  const clean = window.tapeControls.values().clean;
  const summary = window.pulseDashboard.summarize(rows, {
    clean,
    hasWarning: (fill) => window.tapePresentation.hasWarning(fill),
  });
  const wrapper = make("div", "pulse-dashboard");
  wrapper.id = "pulse-dashboard";
  append(wrapper,
    append(make("div", "pulse-meta"),
      make("strong", "", "ROLLING 30 MINUTES"),
      make("span", "", `${summary.rankedCount} ranked rows · ${summary.pricedCount}/${summary.recentCount} with USD values · retained span ${held(summary.coveredSeconds)} · C clean ${clean ? "on" : "off"}`),
    ),
    append(make("div", "pulse-grid"),
      pulseRankTable("pulse-bought", "MOST BOUGHT", summary.bought, "bought"),
      pulseRankTable("pulse-sold", "MOST SOLD", summary.sold, "sold"),
      pulseRankTable("pulse-potential", "MOST POTENTIAL · CLEAN MOMENTUM", summary.potential, "potential"),
    ),
  );
  return wrapper;
}

function boardLane(id, title, rows, valueOf, detailOf, empty) {
  const section = make("section", "board-lane");
  section.id = id;
  append(section, make("h3", "", title));
  if (!rows.length) return append(section, make("p", "board-empty", empty));
  const list = make("ol", "board-list");
  for (const entry of rows.slice(0, 5)) {
    const item = make("li", "board-item");
    const top = make("div", "board-item-top");
    append(top,
      tokenLabel(entry.token, entry.symbol, { pairUrl: entry.pairUrl || entry.pair_url, ignoreCollision: window.tapeSource.isReference() }),
      make("strong", "", valueOf(entry)),
    );
    append(item, top, make("small", "", detailOf(entry)));
    append(list, item);
  }
  return append(section, list);
}

function boardStat(id, label, value, detail, tone = "") {
  const stat = make("div", `board-stat ${tone}`);
  append(stat, make("span", "board-stat-label", label));
  const number = make("strong", "board-stat-value", value);
  number.id = id;
  append(stat, number, make("small", "", detail));
  return stat;
}

function renderMemeBoard() {
  const target = $("meme-board");
  if (!target || !window.tapeSource || !window.pulseDashboard) return;
  const reference = window.tapeSource.isReference();
  const tokenStatus = reference ? window.tapeSource.tokenStatus() : { stale: true };
  const board = window.pulseDashboard.memeBoard(
    reference ? window.tapeSource.rows() : state.data.tape || [],
    reference ? window.tapeSource.tokens() : [],
    { tokenFresh: reference && !tokenStatus.stale, hasWarning: (fill) => window.tapePresentation.hasWarning(fill) },
  );
  const header = make("div", "board-head");
  append(header, make("div", "board-headline", "What is moving now"),
    make("div", "board-coverage", `${board.pricedCount}/${board.recentCount} meme rows priced${board.excludedCount ? ` · ${board.excludedCount} non-trade rows excluded` : ""} · 30m retained window · ${reference ? "tracked traders" : "sampled chain"} · 24h provider list ${board.tokenFresh ? "refreshed" : "unavailable or stale"}`));

  const hero = make("div", "board-hero");
  const stats = make("div", "board-stats");
  const measured = board.pricedCount > 0;
  append(stats,
    boardStat("board-buy-total", "BOUGHT", measured ? usd(board.buyTotal) : "—", "Priced, source-classified buys", "board-stat-buy"),
    boardStat("board-sell-total", "SOLD", measured ? usd(board.sellTotal) : "—", "Priced, source-classified sells", "board-stat-sell"),
    boardStat("board-net-total", "NET FLOW", measured ? signed(board.netTotal) : "—", "Known 30m subtotal", board.netTotal >= 0 ? "board-stat-buy" : "board-stat-sell"),
    boardStat("board-buyer-total", "BUYERS", board.recentCount ? count(board.uniqueBuyers) : "—", "Distinct observed wallets"),
  );
  const flowSection = make("section", "board-flow");
  flowSection.id = "board-watch";
  const chartHead = make("div", "board-chart-head");
  append(chartHead, append(make("div"), make("h3", "", "WHAT TO LOOK INTO"), make("p", "board-caption", "Tracked buying beside the 24h market move")));
  append(flowSection, chartHead);
  append(flowSection, make("p", "board-watch-summary", board.potential.length
    ? `${count(board.potential.length)} ${board.potential.length === 1 ? "token meets" : "tokens meet"} the flow screen in this retained sample. Verify current pool and price before acting.`
    : "No token meets all flow checks in the retained 30m sample. These names are leads to verify, not trade signals."));
  const watchList = make("div", "board-watch-list");
  for (const entry of board.watch) {
    const card = make("div", `board-watch-item${entry.screenPass ? " is-screened" : ""}`);
    const top = make("div", "board-watch-top");
    append(top, tokenLabel(entry.token, entry.symbol, { pairUrl: entry.pairUrl, ignoreCollision: reference }),
      make("span", "board-watch-status", entry.status));
    const detail = make("div", "board-watch-metrics");
    append(detail,
      make("span", "", `${count(entry.buyerCount)} ${entry.buyerCount === 1 ? "buyer" : "buyers"} · ${usd(entry.buyUsd)} bought / ${usd(entry.sellUsd)} sold`),
      make("span", "", `${pct(entry.change24)} in 24h`),
      make("span", "", entry.liquidity === null ? "Pool unavailable" : `${usd(entry.liquidity)} pool`));
    append(card, top, detail);
    append(watchList, card);
  }
  if (!board.watch.length) append(watchList, make("p", "board-empty", "No clean observed buys or fresh 24h movers to compare yet."));
  append(flowSection, watchList, make("p", "board-chart-foot", "30m flow is retained tracked-trader activity · 24h price and pool are provider values"));
  append(hero, stats, flowSection);

  const lanes = make("div", "board-lanes");
  append(lanes,
    boardLane("board-winners", "UP IN 24H", board.winners, (entry) => pct(entry.change24), (entry) => `${usd(entry.liquidity)} pool · provider price`, "No fresh, liquid, unflagged 24h movers."),
    boardLane("board-bought", "MOST BOUGHT", board.bought, (entry) => usd(entry.buyUsd), (entry) => `${count(entry.buyerCount)} ${entry.buyerCount === 1 ? "buyer" : "buyers"} · ${count(entry.buyTrades)} ${entry.buyTrades === 1 ? "buy" : "buys"}`, "No priced buys in 30m."),
    boardLane("board-sold", "MOST SOLD", board.sold, (entry) => usd(entry.sellUsd), (entry) => `${count(entry.sellerCount)} ${entry.sellerCount === 1 ? "seller" : "sellers"} · ${count(entry.sellTrades)} ${entry.sellTrades === 1 ? "sell" : "sells"}`, "No priced sells in 30m."),
    boardLane("board-potential", "FLOW POTENTIAL", board.potential, (entry) => `${entry.score}/100`, (entry) => `${signed(entry.netUsd)} net · ${count(entry.buyerCount)} ${entry.buyerCount === 1 ? "buyer" : "buyers"}`, "No token clears the flow, liquidity and warning checks."),
    boardLane("board-risk", "CHECK FIRST", board.risk, (entry) => usd(entry.buyUsd + entry.sellUsd), (entry) => entry.reasons.join(" · "), "No warning or thin-pool signal in recent rows."),
  );
  const method = make("details", "board-method");
  append(method, make("summary", "", "How these ranks work"),
    make("p", "", "Up in 24h uses the fresh rhtrenches.com price snapshot and requires at least $50k reported pool liquidity and no provider warning. Bought and sold are 30-minute observed USD subtotals after excluding rows the source labels as non-trades. Flow potential is a relative buy-pressure score, not a forecast: it requires at least two buyers, complete USD pricing, $50k reported liquidity, and no warning. Check first shows provider labels or reported liquidity below $50k. Source labels and market values are not independently verified; sampled rows are not complete chain activity."));
  target.replaceChildren(header, hero, lanes, method);
}

const ANALYTICS_REFRESH_MS = 10_000;
const ANALYTICS_FILES = ["tokens", "flow", "radar", "large", "treasury"];
let analyticsPending = false;
let announceNextRefresh = false;

function renderCoverage() {
  renderLiveActivity();
  const panel = $("coverage-panel");
  const historical = observedHistory();
  panel.hidden = !historical;
  if (!historical) return;
  const dimensions = state.data.status.coverage_dimensions || {};
  const labels = { prices: "Prices", history: "History", catalog: "Discovery", snapshot: "Block snapshot", accounting: "Accounting" };
  $("coverage-indicators").replaceChildren();
  $("coverage-details").replaceChildren();
  for (const [name, label] of Object.entries(labels)) {
    const dimension = dimensions[name] || { state: "unknown", note: "Evidence unavailable." };
    const status = String(dimension.state || "unknown").replaceAll("_", " ");
    const entry = make("div");
    append(entry, make("dt", "", label), make("dd", "", status));
    $("coverage-indicators").append(entry);
    $("coverage-details").append(make("p", "", `${label}: ${dimension.note || "Evidence unavailable."}`));
  }
  $("coverage-summary").textContent = `${String(dimensions.history?.state || "unknown").replaceAll("_", " ")} history · observed trade costs only`;
  $("coverage-details").append(make("p", "", "P/L compares confirmed sales with earlier observed purchases using FIFO. Prior holdings, transfers, gas and other venues are excluded. These figures do not establish total wallet profit."));
  $("closed-heading").textContent = "OBSERVED SALES";
  $("tape-subhead").textContent = window.tapeSource.isReference() ? "Public tracked-trader feed from rhtrenches.com · source labels and pricing" : "Observed swap events · pool authentication and pricing details are available on each row";
  $("active-only-label").textContent = "with qualifying observed fills";
  document.querySelector('.keynav').title = "Time windows filter retained tape rows only; accounting uses retained confirmed history";
  for (const [heading, mapping] of [
    ["closed-heading", { closed: "sold", "paid in": "observed cost", "got out": "sale proceeds", made: "matched p/l", return: "trade return", "fomo profile": "wallet" }],
    ["traders-heading", { "p/l on sells": "observed p/l", "p/l on open bags": "unvalued lots", "total p/l": "wallet p/l", closed: "sales", "fomo profile": "wallet" }],
    ["tape-heading", { "fomo profile": "wallet / profile" }],
  ]) {
    for (const header of $(heading).closest('section').querySelectorAll('th')) {
      if (mapping[header.textContent]) header.textContent = mapping[header.textContent];
    }
  }
  $("trader-sort").querySelector('[value="realized_pnl"]').textContent = "sort: observed matched p/l";
  for (const value of ["unrealized_pnl", "net_pnl"]) $("trader-sort").querySelector(`[value="${value}"]`).disabled = true;
}

function renderLiveActivity() {
  const panel = $("live-activity");
  panel.hidden = !observedHistory();
  if (panel.hidden) return;
  const source = window.tapeSource.isReference() ? 'reference' : 'local';
  if (panel.dataset.source !== source) { panel.open = source === 'local'; panel.dataset.source = source; }
  const storage = state.data.status?.capture?.storage;
  $("activity-summary-warning").hidden = !storage?.paused;
  $("activity-summary-warning").textContent = storage?.paused ? `Capture paused${storage.reason ? ` · ${storage.reason}` : ''}` : '';
  $("live-activity-heading").textContent = window.tapeSource.isReference() ? "LOCAL CHAIN ACTIVITY · separate from the tracked-trader tape" : "LIVE ACTIVITY · retained local observations";
  const activity = state.data.live_activity;
  const processing = state.data.status?.processing || {};
  $("activity-count").textContent = activity
    ? `${count(activity.swaps)} observed swap legs · ${count(activity.buys)} buys / ${count(activity.sells)} sells · ${count(activity.transactions)} transactions`
    : "Live activity unavailable · waiting for a tape summary";
  $("activity-pricing").textContent = activity
    ? `${usd(activity.known_volume_usd)} known USD subtotal · ${count(activity.priced_swaps)} priced / ${count(activity.unpriced_swaps)} unpriced · ${count(activity.provisional_swaps)} provisional swap legs · retained in the last ${held(activity.window_seconds)}` : "";
  $("activity-processing").textContent = `Processing lag: ${count(processing.lag_blocks)} blocks · ${held(processing.lag_seconds)} · independent of safe-head confirmation`;
  const error = state.data.status?.capture?.storage?.reason || processing.last_error || state.data.status?.error;
  $("activity-error").hidden = !error;
  $("activity-error").textContent = error ? `Last indexer error: ${error}` : "";
  $("activity-coverage").textContent = activity
    ? `Rows span ${held(activity.observed_span_seconds)}. ${activity.note || "Retained observations include unconfirmed swaps; this is not complete chain volume."}` : "Wallet accounting uses confirmed settlements and cannot measure current tape activity.";
}

// Rebuilt server-side from the trade stream, so they need re-fetching; the tape
// arrives over the socket but these do not.
// The platform's own contracts (TOKEN_MECHANISM.md): what each holds, read
// straight from the chain, and how much of the token supply is staked.
function renderTreasury() {
  const report = state.data.treasury;
  const wrapper = make("div");
  if (!report || !report.configured) {
    append(wrapper, make("p", "tab-note", "No platform contracts configured. Set PLATFORM_CONTRACTS (role -> address) on the server; see TOKEN_MECHANISM.md."));
    return wrapper;
  }
  const staked = report.staked.share_pct === null ? "staked share unknown" : `staked ${count(report.staked.amount)} (${report.staked.share_pct}% of supply)`;
  append(wrapper, make("p", "tab-note", `${staked} · reads ${report.probe}${report.as_of_block ? ` at block ${Number(report.as_of_block).toLocaleString()}` : ""}${report.error ? ` · ${report.error}` : ""}`));
  const rows = [];
  for (const entry of Object.values(report.roles)) {
    for (const holding of entry.holdings) {
      rows.push([entry.display_name, tokenLabel(holding.asset, holding.symbol || "?"), holding.amount === null ? "—" : count(holding.amount), holding.raw ?? "—"]);
    }
  }
  append(wrapper, table([{ label: "CONTRACT" }, { label: "ASSET" }, { label: "HOLDING", num: true }, { label: "BASE UNITS", num: true }], rows));
  return wrapper;
}

async function refreshAnalytics(forceHistorical = false) {
  // Callers decide whether a hidden page should poll: the interval below skips
  // hidden tabs and the visibilitychange listener refreshes on return, so a
  // pane that only reports itself hidden still catches up as soon as it shows.
  if (analyticsPending) return;
  const announce = announceNextRefresh; announceNextRefresh = false;
  analyticsPending = true;
  try {
    if (observedHistory() || forceHistorical) {
      const response = await fetch('/api/dashboard', { cache: 'no-store', signal: pollSignal() });
      if (!response.ok) throw new Error(`dashboard: ${response.status}`);
      const dashboard = await response.json();
      if (!dashboard.status || !dashboard.overview || !Array.isArray(dashboard.traders) || !Array.isArray(dashboard.closed)) throw new Error('Incomplete dashboard response');
      state.data = { ...state.data, ...dashboard };
      refreshCollisions();
      renderCoverage(); renderClosed(); renderTraders(); renderReadout(); renderTape(); renderTab(); renderMemeBoard();
      const updated = `Updated ${displayTime()}`;
      setTextIfChanged($("coverage-refresh-note"), updated);
      if (announce) setTextIfChanged($("coverage-refresh-status"), updated);
      return;
    }
    const updated = await Promise.all(ANALYTICS_FILES.map(async (name) => {
      const response = await fetch(`/api/${name}`, { cache: "no-store", signal: pollSignal() });
      if (!response.ok) throw new Error(`${name}: ${response.status}`);
      return [name, await response.json()];
    }));
    for (const [name, value] of updated) state.data[name] = value;
    renderTab(); renderMemeBoard();
  } catch {
    // A failed refresh leaves the last good view in place rather than blanking it.
    if (observedHistory()) {
      const failed = "Refresh unavailable · showing the last successful snapshot";
      setTextIfChanged($("coverage-refresh-note"), failed);
      if (announce) setTextIfChanged($("coverage-refresh-status"), failed);
    }
  } finally {
    analyticsPending = false;
  }
}

function renderTab() {
  const panel = $("tab-panel");
  panel.replaceChildren(state.tab === "tokens" ? renderTokens() : state.tab === "flow" ? renderFlow() : state.tab === "pulse" ? renderPulse() : state.tab === "treasury" ? renderTreasury() : renderRadar());
  renderTabNote();
}

function renderTabNote() {
  const node = $("tab-note");
  if (!node) return;
  if (state.tab === "pulse") {
    const clean = window.tapeControls.values().clean;
    node.textContent = `Rolling rankings from timestamped rows retained by the selected tape source; this is not complete market activity. Most potential is a relative clean-momentum score (45% net buy flow, 35% unique buyer breadth, 20% buy activity, weighted by buy pressure), not a probability or recommendation. C clean is ${clean ? "on and also filters bought/sold" : "off; potential still excludes warning-labeled tokens"}.`;
    node.classList.remove("is-snapshot");
    return;
  }
  if (state.tab === 'tokens' && window.tapeSource.isReference()) {
    const source = window.tapeSource.tokenStatus();
    const age = Number.isFinite(source.fetched_at) ? `${Math.max(0, Math.round(Date.now() / 1000 - source.fetched_at))}s ago` : 'not yet';
    node.textContent = `rhtrenches.com token list · fetched ${age}${source.stale ? ' · stale or unavailable assessment' : ''}${source.error ? ` · ${source.error}` : ''} · activity, holders and market signals supplied by this service; labels are not independently verified here`;
    node.classList.toggle('is-snapshot', source.stale);
    return;
  }
  const info = state.data.status?.analytics;
  if (!info) { node.textContent = ""; return; }
  if (!info.live) {
    node.textContent = "captured snapshot — frozen at the time of capture, not updating";
    node.classList.add("is-snapshot");
    return;
  }
  const seconds = Math.max(0, Math.floor(Date.now() / 1000) - info.since);
  node.textContent = `live · rebuilt from ${held(seconds)} of observed trades across ${Number(info.tokens_tracked).toLocaleString()} tokens · missing prices leave totals blank · observed net is not a wallet balance; first seen is not pool creation · ${info.unavailable.join(", ")} need history this indexer does not hold and stay blank`;
  node.classList.remove("is-snapshot");
}

function renderReadout() {
  const overview = state.data.overview;
  const status = state.data.status;
  if (!overview || !status) return;
  renderCoverage();
  const historical = observedHistory();
  const recent = historical ? null : overview.last_5m;
  const rate = recent ? (recent.buys + recent.sells) / 5 : null;
  const meterOn = "▓".repeat(Math.min(10, Math.round(rate / 2)));
  const meterOff = "░".repeat(10 - meterOn.length);
  const best = overview.biggest_win;
  const biggest = overview.biggest_buy;
  const live = status.datasets?.chain_head === "live";
  const block = status.last_block == null ? "waiting" : Number(status.last_block).toLocaleString();
  const lag = status.lag_seconds == null ? "waiting" : `${Number(status.lag_seconds).toFixed(1)}s`;
  // The provider delivers its log stream from a fixed offset in the past, so the
  // block height and the trades behind it are two different clocks. Show both.
  const streamLagBlocks = status.sampling?.stream_lag_blocks;
  const ingest = status.sampling?.ingest;
  // A dead log stream is not "behind": say what is actually feeding the tape.
  const feedLag = ingest && ingest !== "log-subscription" && status.source !== "fixture"
    ? `  <span class="label">stream</span> <span class="warn">${escapeHtml(ingest === "http-sampler" ? "refused · sampling head, retrying" : ingest)}</span>`
    : streamLagBlocks
      ? `  <span class="label">stream</span> ${held(Math.round(streamLagBlocks / 10))} behind`
      : "";
  const mode = dataMode();
  const coverage = coverageNote();
  const pricingText = pricingNote();
  $("readout").innerHTML = [
    `<span class="label">chain</span> robinhood/${Number(status.chain_id)}  <span class="label">${historical ? "observed addresses" : "wallets"}</span> ${count(status.wallets)}  <span class="label">block</span> ${block}  <span class="label">feed</span> ${escapeHtml(status.source || "fixture")}  <span class="label">head lag</span> ${lag}${feedLag}  <span class="label">${status.sampling?.exhaustive ? "streamed" : "sampled"}</span> ${escapeHtml(coverage || "n/a")}  <span class="${live ? "live" : "snapshot"}">${escapeHtml(mode)}</span>`,
    pricingText ? `<span class="label">pricing</span> ${escapeHtml(pricingText)} <span class="muted">estimated USD; assumes ${escapeHtml(anchorNames(status.pricing?.anchors) || "stablecoin anchors")} = $1, not an independent fiat price</span>` : "",
    `<span class="label">${historical ? "CONFIRMED WALLET ACCOUNTING" : `${escapeHtml((overview.window || "24h").toUpperCase())} SNAPSHOT`}</span>  <span class="label">traded</span> <span class="strong ${overview.volume == null ? "flat" : ""}">${usd(overview.volume)}</span>${historical && overview.volume == null ? ` <span class="muted">(${usd(overview.known_volume)} known priced subtotal · ${count(overview.unpriced_fills)} unpriced)</span>` : ""}  ${count(overview.buys)} buys / ${count(overview.sells)} sells  ${count(overview.active_traders)} wallets  ${count(overview.tokens)} tokens  <span class="label">win</span> <span class="${overview.win_rate == null ? "flat" : ""}">${winRate(overview.win_rate)}</span> <span class="muted">(${count(overview.closed_trades)} ${historical ? "observed sales" : "closed"})</span>`,
    `     <span class="label">${historical ? "best observed match" : "biggest win"}</span> <span class="strong ${profitClass(best?.pnl_usd)}">${signed(best?.pnl_usd)}</span>${best ? ` ${escapeHtml(best.handle)} ${escapeHtml(best.symbol)} ${pct(best.pct ?? best.pnl_pct, 0)} held ${held(best.opened_ts == null ? null : best.closed_ts - best.opened_ts)}` : ""}   <span class="label">biggest buy</span> <span class="strong ${biggest?.usd == null ? "flat" : ""}">${usd(biggest?.usd)}</span>${biggest ? ` ${escapeHtml(biggest.handle)} ${escapeHtml(biggest.symbol)} ${displayTime(biggest.ts)}` : ""}`,
    recent ? `     <span class="label">activity</span> ${meterOn}<span class="meter-off">${meterOff}</span> ${rate.toFixed(1)} fills/min  ${recent.buys}B ${recent.sells}S  ${usd(recent.volume)} <span class="muted">${historical ? "confirmed observed settlements" : "24h analytics from snapshot · live rows priced from on-chain swaps"}</span>` : "",
    historical ? `<span class="label">observed matched p/l</span> <span class="${profitClass(overview.realized_pnl)}">${signed(overview.realized_pnl)}</span> <span class="muted">FIFO purchase costs · excludes prior holdings, transfers, gas and unobserved venues · wallet returns unavailable</span>` : "",
  ].filter(Boolean).join("\n");
  $("footer-readout").textContent = `${status.wallets} ${historical ? "observed addresses (may include routers)" : "tracked wallets"} · chain ${status.chain_id} · ${mode}${coverage ? ` · ${coverage}` : ""} · ${historical ? "accounting uses retained confirmed observations; see independent coverage indicators above" : `analytics snapshot from ${displayStamp(status.first_ts)}`} · sampled feed is not a complete record of the chain · read-only, no wallet keys, no trading, nothing here is advice`;
  $("feed-note").textContent = mode;
  $("feed-note").classList.toggle("is-live", live);
}

function renderSession() {
  if (window.tapeSource.isReference()) { $("session").textContent = "rhtrenches.com · tracked-trader tape · external source"; return; }
  const seconds = Math.floor((Date.now() - state.session.since) / 1000);
  const demo = state.feed.mode === "fixture" ? "demo " : "";
  $("session").textContent = `${demo}session ${usd(state.session.usd)} · ${state.session.fills} ${demo}fills · ${state.session.buys}B ${state.session.sells}S · ${held(seconds)}`;
}

function stat(label, value, className = "") {
  const block = make("div", "stat");
  append(block, make("dt", "", label), make("dd", className, value));
  return block;
}

function openTrader(handle) {
  const trader = (state.data.traders || []).find((item) => item.handle === handle);
  if (!trader) return;
  const content = $("modal-content");
  content.replaceChildren();
  const head = make("div", "modal-head");
  const historical = observedHistory();
  append(head,
    make("h3", "", trader.handle),
    make("div", "dim", historical ? `${trader.fills} qualifying fills in retained confirmed history` : `${count(trader.followers)} followers · ${trader.fills} fills in captured window`),
    make("div", "modal-address", trader.address),
    append(make("div", "modal-links"), profileLink(trader), externalLink(scanAddress(trader.address), "scan")),
  );
  const grid = make("dl", "stat-grid");
  append(grid,
    stat(historical ? "P/L VS OBSERVED COST" : `P/L ON SELLS · ${(state.data.overview?.window || "24h").toUpperCase()} SNAPSHOT`, signed(trader.realized_pnl), profitClass(trader.realized_pnl)),
    stat("P/L ON OPEN BAGS", signed(trader.unrealized_pnl), profitClass(trader.unrealized_pnl)),
    stat("TOTAL P/L", signed(trader.net_pnl), profitClass(trader.net_pnl)),
    stat("WON", winRate(trader.win_rate)),
    stat(historical ? "OBSERVED SALES" : "POSITIONS FULLY CLOSED", trader.closed_trades),
    stat("BEST TRADE", signed(trader.best_trade), profitClass(trader.best_trade)),
    stat("WORST TRADE", signed(trader.worst_trade), profitClass(trader.worst_trade)),
    stat(historical ? "REMAINING OBSERVED LOTS" : "BAGS OPEN NOW", trader.open_bags),
    stat("OPEN COST", usd(trader.open_cost)),
    stat("OPEN VALUE", usd(trader.open_value)),
  );
  append(content, head, grid, make("div", "modal-title", historical
    ? "Observed FIFO purchase costs only. Prior holdings, transfers, gas and other venues are excluded. Remaining lots do not establish current wallet balances; total wallet returns stay unavailable."
    : "OFFLINE SNAPSHOT — detail history is not queried from the live service"));
  $("trader-modal").hidden = false;
  $("modal-close").focus();
}

function closeModal() {
  $("trader-modal").hidden = true;
}

function showSyntheticFill() {
  if (state.feed.mode !== "fixture") return;
  const source = state.data.tape || [];
  if (!source.length || document.hidden) return;
  const index = Math.floor((Date.now() - state.session.since) / 3700) % Math.min(40, source.length);
  const fill = { ...source[index], ts: Date.now() / 1000, id: Date.now() };
  state.session.usd += fill.usd || 0;
  state.session.fills += 1;
  state.session[fill.side === "buy" ? "buys" : "sells"] += 1;
  renderSession();
  const row = fillRow(fill, true);
  row.classList.add("demo-fill");
  row.title = "Demo row: generated from the offline fixture, not a real trade";
  const demoTag = make("span", "demo-tag", "demo");
  row.children[2]?.prepend(demoTag, " ");
  const body = $("tape-body");
  body.prepend(row);
  // Same row cap the live tape applies to the selected window.
  const cap = WINDOW_LIMITS[state.window] ?? WINDOW_LIMITS.all;
  while (body.children.length > cap) body.lastElementChild.remove();
  if (state.follow && $("tape-scroll").scrollTop < 40) $("tape-scroll").scrollTop = 0;
  if (!fill.flags?.length && fill.usd >= 5000) {
    const callout = $("fill-callout");
    callout.textContent = `>> DEMO ${fill.handle} ${fill.side.toUpperCase()} ${usd(fill.usd)} ${fill.symbol || ""}  ${dexUrl(fill.token)}`;
    callout.className = `fill-callout ${fill.side}`;
    callout.hidden = false;
    callout.style.animation = "none";
    void callout.offsetWidth;
    callout.style.animation = "";
    setTimeout(() => { callout.hidden = true; }, 2400);
  }
}

async function boot() {
  const live = state.data.status?.datasets?.chain_head === "live";
  const lines = [
    `> connecting to robinhood chain (${state.data.status?.chain_id || 4663}) ........ ${live ? "ok" : "fallback"}`,
    observedHistory() ? "> loading verified settlement observations .... ok" : "> loading 108 tracked fomo.family wallets ..... ok",
    observedHistory() ? "> rebuilding observed purchase costs .......... ok" : "> loading processed analytics snapshot ........ ok",
    live ? "> decoding swaps and pricing fills ........... ok" : "> replaying the fixture tape",
  ];
  const target = $("readout");
  const shown = [];
  for (const line of lines) {
    shown.push(line);
    target.textContent = `${shown.join("\n")} █`;
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  await new Promise((resolve) => setTimeout(resolve, 160));
  renderReadout();
}

function applyLiveFill(fill, render = true, deferTrim = false) {
  if (!fill?.id || state.observationIds.has(fill.id)) return;
  rememberBrowserObservation(fill);
  state.data.tape.unshift(fill);
  if (!deferTrim) state.data.tape = state.data.tape.slice(0, 500);
  if ((fill.usd ?? 0) >= LARGE_FLOOR) {
    state.data.large = [fill, ...(state.data.large || [])];
    if (!deferTrim) state.data.large = state.data.large.slice(0, 500);
  }
  state.session.usd += Number(fill.usd || 0);
  state.session.fills += 1;
  state.session[fill.side === "buy" ? "buys" : "sells"] += 1;
  state.rate.count += 1;
  const elapsed = (Date.now() - state.rate.since) / 1000;
  if (elapsed >= 3) {
    state.rate.perSecond = state.rate.count / elapsed;
    state.rate.count = 0;
    state.rate.since = Date.now();
  }
  if (!render || window.tapeSource.isReference()) return;
  scheduleSessionRender();
  scheduleTapeRender();
}

async function recoverRecentTape(socket) {
  const revision = state.feed.reorgRevision;
  try {
    const response = await fetch('/api/tape', { cache: 'no-store', signal: pollSignal() });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const rows = await response.json();
    if (!Array.isArray(rows)) throw new Error('invalid tape response');
    if (state.feed.socket !== socket || socket.readyState !== WebSocket.OPEN) return;
    if (revision !== state.feed.reorgRevision) { recoverRecentTape(socket); return; }
    // Merge the API snapshot with fills that may have arrived over the socket
    // while the request was in flight, then keep the newest rows by timestamp.
    for (const fill of rows) applyLiveFill(fill, false, true);
    const newestFirst = (a, b) => b.ts - a.ts || (b.block ?? 0) - (a.block ?? 0);
    state.data.tape.sort(newestFirst);
    state.data.tape = state.data.tape.slice(0, 500);
    if (state.data.large) {
      state.data.large.sort(newestFirst);
      state.data.large = state.data.large.slice(0, 500);
    }
    state.observationRecoveryError = null;
    scheduleSessionRender();
    scheduleTapeRender();
  } catch (error) {
    if (state.feed.socket !== socket) return;
    state.observationRecoveryError = error.message;
    scheduleTapeRender();
  }
}

function connectFeed() {
  if (state.feed.mode === "fixture") return;
  const protocol = location.protocol === "https:" ? "wss:" : "ws:";
  const socket = new WebSocket(`${protocol}//${location.host}/ws`);
  state.feed.socket = socket;
  socket.addEventListener("open", () => {
    if (state.feed.hasConnected) state.observationGaps += 1;
    state.feed.hasConnected = true;
    state.feed.reconnects = 0;
    recoverRecentTape(socket);
  });
  socket.addEventListener("message", (event) => {
    let message;
    try { message = JSON.parse(event.data); } catch { return; }
    if (message.type === 'reference-update') { window.tapeSource.accept(message.data); return; }
    if (message.type === "fill") applyLiveFill(message.data);
    // Complete coverage delivers hundreds of trades a second, so the server
    // sends them in batches; render once for the whole batch.
    if (message.type === "fills" && Array.isArray(message.data)) {
      for (const fill of message.data) applyLiveFill(fill, false);
      if (!window.tapeSource.isReference()) { scheduleSessionRender(); scheduleTapeRender(); }
    }
    if (message.type === "reorg" && message.data) {
      state.feed.reorgRevision += 1;
      state.data.tape = (state.data.tape || []).filter((fill) => (fill.block ?? 0) < message.data.block);
      state.data.large = (state.data.large || []).filter((fill) => (fill.block ?? 0) < message.data.block);
      state.observationRows = state.observationRows.filter((fill) => (fill.block ?? 0) < message.data.block);
      state.observationIds = new Set(state.observationRows.map((fill) => fill.id));
      if (observedHistory()) refreshAnalytics();
      scheduleTapeRender();
      recoverRecentTape(socket);
    }
    if ((message.type === "hello" || message.type === "status") && message.data) {
      if (message.data.datasets?.analytics === "observed-history") {
        // Financial values and their coverage must advance together. A socket
        // status alone cannot relabel the last rendered accounting snapshot.
        if (!observedHistory()) refreshAnalytics(true);
        return;
      }
      state.data.status = message.data;
      state.feed.mode = message.data.datasets?.chain_head === "live" ? "live" : "server-fallback";
      const before = collidingTokens.size;
      refreshCollisions();
      renderReadout();
      if (collidingTokens.size !== before) scheduleTapeRender();
    }
  });
  socket.addEventListener("close", () => {
    if (state.feed.mode === "fixture") return;
    state.feed.reconnects += 1;
    setTimeout(connectFeed, Math.min(15_000, 1_000 * (2 ** Math.min(4, state.feed.reconnects))));
  });
}

function setWindow(windowName) {
  state.window = windowName;
  document.querySelectorAll("[data-window]").forEach((button) => button.classList.toggle("is-on", button.dataset.window === windowName));
  renderTape();
  renderReadout();
}

// Complete ingest means ~94 trades/second, which no single default can make
// readable without hiding most of the chain, so the floor is the viewer's
// choice and the unfiltered rate stays on screen beside it.
function cycleMinUsd() {
  const index = MIN_USD_STEPS.indexOf(state.minUsd);
  window.tapeControls.setMin(MIN_USD_STEPS[(index + 1) % MIN_USD_STEPS.length]);
}

function wireControls() {
  $('landscape-range').addEventListener('change', (event) => {
    if (!Object.hasOwn(LANDSCAPE_RANGE_SECONDS, event.target.value)) return;
    state.landscapeRange = event.target.value;
    try { localStorage.setItem(LANDSCAPE_RANGE_KEY, state.landscapeRange); } catch {}
    renderTapeLandscape(windowedFills());
  });
  document.querySelectorAll('[data-landscape-mode]').forEach((button) => button.addEventListener('click', () => {
    state.landscapeMode = button.dataset.landscapeMode;
    try { localStorage.setItem(LANDSCAPE_MODE_KEY, state.landscapeMode); } catch {}
    renderTapeLandscape(windowedFills());
  }));
  window.addEventListener('tape-source-change', (event) => {
    if (event.detail?.kind === 'update') { scheduleTapeRender(); renderSession(); if (["tokens", "pulse"].includes(state.tab)) renderTab(); }
    else { renderTape(); renderMemeBoard(); renderReadout(); renderSession(); if (["tokens", "pulse"].includes(state.tab)) renderTab(); }
  });
  window.addEventListener('tape-filters-change', (event) => {
    state.minUsd = event.detail.minUsd ?? 0;
    $("min-usd").classList.toggle('is-on', state.minUsd > 0);
    $("min-usd").querySelector('span').textContent = usdStepLabel(state.minUsd);
    $("clean-toggle").classList.toggle('is-on', Boolean(event.detail.clean));
    $("clean-toggle").querySelector('span').textContent = event.detail.clean ? "on" : "off";
    renderTape();
    if (state.tab === "pulse") renderTab();
  });
  $("refresh-evidence").addEventListener("click", () => { announceNextRefresh = true; void refreshAnalytics(); });
  document.querySelectorAll("[data-window]").forEach((button) => button.addEventListener("click", () => setWindow(button.dataset.window)));
  $("tape-filter").addEventListener("input", (event) => { state.filter = event.target.value.trim(); renderTape(); });
  $("filter-shortcut").addEventListener("click", () => $("tape-filter").focus());
  $("stocks-toggle").addEventListener("click", () => {
    state.stocks = !state.stocks;
    $("stocks-toggle").classList.toggle("is-on", state.stocks);
    $("stocks-toggle").querySelector("span").textContent = state.stocks ? "on" : "off";
    renderTape();
  });
  $("follow-toggle").addEventListener("click", () => {
    state.follow = !state.follow;
    $("follow-toggle").classList.toggle("is-on", state.follow);
    $("follow-toggle").querySelector("span").textContent = state.follow ? "on" : "off";
  });
  $("clean-toggle").addEventListener("click", () => window.tapeControls.toggleClean());
  $("min-usd").addEventListener("click", cycleMinUsd);
  $("pulse-shortcut").addEventListener("click", () => {
    document.querySelector('[data-tab="pulse"]').click();
    $("tab-heading").scrollIntoView({ behavior: "smooth", block: "start" });
  });
  $("sound-toggle").addEventListener("click", () => {
    state.sound = !state.sound;
    $("sound-toggle").classList.toggle("is-on", state.sound);
    $("sound-toggle").querySelector("span").textContent = state.sound ? "on" : "off";
  });
  $("trader-sort").addEventListener("change", (event) => { state.sort = event.target.value; renderTraders(); });
  $("active-only").addEventListener("change", (event) => { state.activeOnly = event.target.checked; renderTraders(); });
  const analyticsTabs = [...document.querySelectorAll(".tabbar [data-tab]")];
  const selectAnalyticsTab = (button, focus = false) => {
    state.tab = button.dataset.tab;
    for (const tab of analyticsTabs) {
      const selected = tab === button;
      tab.classList.toggle("is-active", selected);
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
    }
    $("tab-panel").setAttribute("aria-labelledby", button.id);
    renderTab();
    if (focus) button.focus();
  };
  analyticsTabs.forEach((button) => button.addEventListener("click", () => selectAnalyticsTab(button)));
  document.querySelector(".tabbar").addEventListener("keydown", (event) => {
    const current = analyticsTabs.indexOf(event.target);
    if (current < 0) return;
    const next = event.key === "ArrowRight" ? (current + 1) % analyticsTabs.length
      : event.key === "ArrowLeft" ? (current + analyticsTabs.length - 1) % analyticsTabs.length
      : event.key === "Home" ? 0 : event.key === "End" ? analyticsTabs.length - 1 : -1;
    if (next < 0) return;
    event.preventDefault();
    selectAnalyticsTab(analyticsTabs[next], true);
  });
  $("modal-close").addEventListener("click", closeModal);
  $("trader-modal").addEventListener("click", (event) => { if (event.target === $("trader-modal")) closeModal(); });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") { closeModal(); return; }
    if (["INPUT", "SELECT"].includes(event.target.tagName) || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "m") { cycleMinUsd(); return; }
    if (event.key.toLowerCase() === "c") { window.tapeControls.toggleClean(); return; }
    if (event.key.toLowerCase() === "d") { $("pulse-shortcut").click(); return; }
    const windows = { "1": "1h", "2": "24h", "3": "7d", "4": "30d", "5": "all" };
    if (windows[event.key]) setWindow(windows[event.key]);
    if (event.key === "/") { event.preventDefault(); $("tape-filter").focus(); }
    if (event.key.toLowerCase() === "t") $("stocks-toggle").click();
    if (event.key.toLowerCase() === "f") $("follow-toggle").click();
    if (event.key.toLowerCase() === "s") $("sound-toggle").click();
  });
}

async function init() {
  wireControls();
  let payloads;
  try {
    payloads = await Promise.all(DATA_FILES.map(async (name) => {
      const response = await fetch(`/api/${name}`, { cache: "no-store" });
      if (!response.ok) throw new Error(`api ${name}: ${response.status}`);
      return [name, await response.json()];
    }));
    state.feed.mode = "server-fallback";
  } catch {
    payloads = await Promise.all(DATA_FILES.map(async (name) => {
      const response = await fetch(`data/${name}.json`);
      if (!response.ok) throw new Error(`fixture ${name}: ${response.status}`);
      return [name, await response.json()];
    }));
    state.feed.mode = "fixture";
    payloads = payloads.map(([name, value]) => name === "status" ? [name, {
      ...value,
      mode: "offline",
      source: "fixture",
      live_transfers: 0,
      datasets: { chain_head: "unavailable", tape: "snapshot", analytics: "snapshot" },
    }] : [name, value]);
  }
  state.data = Object.fromEntries(payloads);
  if (observedHistory()) {
    const response = await fetch('/api/dashboard', { cache: 'no-store' });
    if (!response.ok) throw new Error(`dashboard: ${response.status}`);
    const dashboard = await response.json();
    if (!dashboard.status || !dashboard.overview || !Array.isArray(dashboard.traders) || !Array.isArray(dashboard.closed)) throw new Error('Incomplete dashboard response');
    state.data = { ...state.data, ...dashboard };
  }
  state.snapshotTs = state.data.status.snapshot_ts ?? Math.max(0, ...(state.data.tape || []).map((fill) => fill.ts).filter(Number.isFinite));
  for (const fill of state.data.tape || []) rememberBrowserObservation(fill);
  window.tapeSource.init(state.data.status);
  window.tapeControls.publish();
  refreshCollisions();
  renderCoverage();
  renderTape();
  renderClosed();
  renderTraders();
  renderTab();
  renderMemeBoard();
  renderSession();
  await boot();
  if (state.feed.mode !== "fixture") connectFeed();
  setInterval(() => { if (!document.hidden) renderSession(); }, 1000);
  setInterval(showSyntheticFill, 3700);
  if (state.feed.mode !== "fixture") {
    setInterval(() => { if (!document.hidden) scheduleTapeObservation(); }, 30_000);
    // Prime the large-trade buffer so the size filter works on the first click
    // rather than after the first poll.
    refreshAnalytics();
    setInterval(() => { if (!document.hidden) void refreshAnalytics(); }, ANALYTICS_REFRESH_MS);
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) return;
      renderSession(); scheduleTapeObservation(); void refreshAnalytics();
    });
  }
}

init().catch((error) => {
  $("readout").textContent = `failed to load dashboard: ${error.message}`;
  console.error(error);
});

window.addEventListener("desktop-preferences-change", () => { renderTape(); renderClosed(); renderReadout(); });
