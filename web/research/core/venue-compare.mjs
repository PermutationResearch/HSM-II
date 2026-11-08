// One bounded batch of public reads for one question: how BTC compares between Backpack and
// Hyperliquid perpetuals, and what Polymarket is showing. Read-only: no keys, no accounts, no orders.
// Three representations reference the same saved run: snapshots feed the calculation,
// modelEnvelope() feeds the model, and buildRender() feeds the existing cards.
import { createMarketData } from '../sources/market-data/market-data.mjs';
import { createMacroBoard } from '../sources/macro-board/macro-board.mjs';
import { visualSpecStream, validateVisual } from './json-runtime/visual-catalog.mjs';
import { compare, isDecimal } from './decimal.mjs';
import { canonicalJson, createSnapshot, sha256, snapshotIntact } from './evidence-snapshot.mjs';
import { calculateVenueCompare, calculateVenueCompareV1, CALC_ID, CALC_VERSION, POLICY, providerTimeMs } from './venue-compare-calc.mjs';
import { openRunStore } from './research-run-store.mjs';

const BACKPACK_SYMBOL = 'BTC_USDC_PERP';
const HYPERLIQUID_COIN = 'BTC';
const DEFAULT_POLYMARKET_QUERY = 'Bitcoin';
const LIMITS = Object.freeze({ max_sources: 3, per_source_timeout_ms: 12000, max_response_bytes: 2_000_000 });
const MAX_POLYMARKET_MARKETS = 5;
const CARD_RULES_CHARACTERS = 600;

// Every calculation version a saved receipt may name; old ones stay so their runs reproduce.
const calculations = new Map([[`${CALC_ID}@1`, calculateVenueCompareV1], [`${CALC_ID}@${CALC_VERSION}`, calculateVenueCompare]]);

// Keeps the exact provider bytes while the existing market-data code parses them for its card.
function recordingFetch(fetchImpl, signal) {
  const records = [];
  const fetchAndRecord = async (url, options = {}) => {
    const signals = [options.signal, signal].filter(Boolean);
    const response = await fetchImpl(url, signals.length ? { ...options, signal: signals.length === 1 ? signals[0] : AbortSignal.any(signals) } : options);
    const reader = response.body?.getReader();
    const chunks = [];
    let size = 0;
    if (reader) {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.byteLength;
        if (size > LIMITS.max_response_bytes) {
          await reader.cancel();
          throw new Error('Provider response exceeded the size limit');
        }
        chunks.push(value);
      }
    }
    const bytes = Buffer.concat(chunks);
    records.push({ url: String(url), request_body: options.body ?? null, status: response.status, text: bytes.toString('utf8'), bytes: bytes.length });
    return new Response(bytes, { status: response.status, headers: response.headers });
  };
  return { fetch: fetchAndRecord, records };
}

function withTimeout(promise, ms, label) {
  let timer;
  const timeout = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`${label} timed out after ${ms} ms`)), ms); });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

// Sources declare their concurrency. An undeclared policy is refused before any request starts.
// A Stop (`signal`) ends the whole batch: the run fails rather than saving partial evidence.
export async function runBoundedBatch(sources, { maxSources = LIMITS.max_sources, timeoutMs = LIMITS.per_source_timeout_ms, signal } = {}) {
  if (sources.length > maxSources) throw new Error(`Batch of ${sources.length} exceeds the limit of ${maxSources}`);
  for (const source of sources) {
    if (source.concurrency !== 'parallel-read') throw new Error(`Source ${source.role} has no declared parallel-read policy`);
  }
  signal?.throwIfAborted();
  const stopped = signal ? new Promise((_, reject) => signal.addEventListener('abort', () => reject(signal.reason), { once: true })) : null;
  stopped?.catch(() => {});
  const batch = Promise.allSettled(sources.map(source => withTimeout(Promise.resolve().then(source.run), timeoutMs, source.role)));
  const settled = await (stopped ? Promise.race([batch, stopped]) : batch);
  return sources.map((source, index) => ({ role: source.role, ...(settled[index].status === 'fulfilled' ? { value: settled[index].value } : { error: String(settled[index].reason?.message ?? settled[index].reason).slice(0, 300) }) }));
}

const parseList = value => {
  if (Array.isArray(value)) return value;
  try { const parsed = JSON.parse(value); return Array.isArray(parsed) ? parsed : []; } catch { return []; }
};

function backpackSource(fetchImpl, now, signal) {
  return {
    role: 'backpack',
    concurrency: 'parallel-read',
    url: `https://api.backpack.exchange/api/v1/depth?symbol=${BACKPACK_SYMBOL}&limit=5`,
    units: { price: 'USDC per BTC', size: 'BTC' },
    request: { symbol: BACKPACK_SYMBOL, limit: 5 },
    run: async () => {
      const recorder = recordingFetch(fetchImpl, signal);
      const card = await createMarketData({ fetchImpl: recorder.fetch, now }).backpackBook({ symbol: BACKPACK_SYMBOL });
      const raw = recorder.records.at(-1), body = JSON.parse(raw.text);
      return createSnapshot({
        source_id: 'backpack-public-depth', source_url: raw.url, request: { symbol: BACKPACK_SYMBOL, limit: 5 }, observed_at_ms: now(),
        provider_time: { timestamp: body.timestamp ?? null, sequence: body.lastUpdateId ?? null, unit: 'microseconds' },
        units: { price: 'USDC per BTC', size: 'BTC' }, fields: { symbol: BACKPACK_SYMBOL, bids: body.bids, asks: body.asks }, card,
        coverage: { time_basis: 'local_receipt', levels_requested_per_side: 5 }, raw_sha256: sha256(raw.text), raw_bytes: raw.bytes, truncated: true,
      });
    },
  };
}

function hyperliquidSource(fetchImpl, now, signal) {
  return {
    role: 'hyperliquid',
    concurrency: 'parallel-read',
    url: 'https://api.hyperliquid.xyz/info',
    units: { price: 'USD, USDC-settled perpetual' },
    request: { type: 'metaAndAssetCtxs', coin: HYPERLIQUID_COIN },
    run: async () => {
      const recorder = recordingFetch(fetchImpl, signal);
      const card = await createMacroBoard({ fetchImpl: recorder.fetch, now })();
      const raw = recorder.records.find(record => JSON.parse(record.request_body ?? '{}').dex === '');
      if (!raw || raw.status !== 200) throw new Error('Hyperliquid perpetual contexts are unavailable');
      const [meta, contexts] = JSON.parse(raw.text);
      const index = meta.universe.findIndex(item => item.name === HYPERLIQUID_COIN);
      if (index < 0) throw new Error('Hyperliquid did not list BTC');
      const { midPx = null, markPx = null, oraclePx = null, funding = null, prevDayPx = null } = contexts[index];
      return createSnapshot({
        source_id: 'hyperliquid-meta-and-asset-ctxs', source_url: raw.url, request: { type: 'metaAndAssetCtxs', coin: HYPERLIQUID_COIN }, observed_at_ms: now(),
        units: { price: 'USD, USDC-settled perpetual' }, fields: { coin: HYPERLIQUID_COIN, midPx, markPx, oraclePx, funding, prevDayPx }, card,
        coverage: { time_basis: 'local_receipt', markets_kept: 1, markets_in_response: meta.universe.length }, raw_sha256: sha256(raw.text), raw_bytes: raw.bytes, truncated: true,
      });
    },
  };
}

function compactPolymarketCard(card) {
  return {
    ...card,
    events: card.events.slice(0, 3).map(event => ({
      ...event,
      markets: event.markets.slice(0, 3).map(market => ({ ...market, resolution_rules: market.resolution_rules?.slice(0, CARD_RULES_CHARACTERS) ?? null })),
    })),
  };
}

function polymarketSource(fetchImpl, now, query, signal) {
  return {
    role: 'polymarket',
    concurrency: 'parallel-read',
    url: 'https://gamma-api.polymarket.com/public-search',
    units: { price: 'USDC per outcome share, 0 to 1, indicative' },
    request: { query, limit: 3 },
    run: async () => {
      const recorder = recordingFetch(fetchImpl, signal);
      const card = await createMarketData({ fetchImpl: recorder.fetch, now }).searchPolymarket({ query, limit: 3 });
      const raw = recorder.records.at(-1), body = JSON.parse(raw.text);
      const markets = (Array.isArray(body.events) ? body.events : []).flatMap(event => (Array.isArray(event.markets) ? event.markets : []))
        .filter(market => market.closed === false).slice(0, MAX_POLYMARKET_MARKETS)
        .map(market => {
          const labels = parseList(market.outcomes), prices = parseList(market.outcomePrices);
          return { question: String(market.question ?? 'Market').slice(0, 300), outcomes: labels.slice(0, 10).map((label, i) => ({ label: String(label).slice(0, 100), price: prices[i] ?? null })) };
        });
      return createSnapshot({
        source_id: 'polymarket-gamma-public-search', source_url: raw.url, request: { query, limit: 3 }, observed_at_ms: now(),
        units: { price: 'USDC per outcome share, 0 to 1, indicative' }, fields: { query, markets }, card: { ...compactPolymarketCard(card), query },
        coverage: { time_basis: 'local_receipt', markets_kept: markets.length }, raw_sha256: sha256(raw.text), raw_bytes: raw.bytes, truncated: true,
      });
    },
  };
}

function failedSnapshot(source, error, now) {
  return createSnapshot({ source_id: `${source.role}-unavailable`, source_url: source.url, request: source.request, observed_at_ms: now(), units: source.units, coverage: { time_basis: 'local_receipt', markets_kept: 0 }, errors: [error] });
}

function calculationRecords(calc, snapshots) {
  const bp = snapshots.backpack?.source_url, hl = snapshots.hyperliquid?.source_url;
  const row = (measure, value, unit, source) => ({ measure, value: value ?? 'Unavailable', unit, source });
  return [
    row('Backpack best bid', calc.backpack.best_bid, 'USDC', bp),
    row('Backpack best ask', calc.backpack.best_ask, 'USDC', bp),
    row('Backpack midpoint', calc.backpack.mid, 'USDC', bp),
    row('Backpack spread', calc.backpack.spread_bps, 'bps of midpoint', bp),
    row('Hyperliquid midpoint', calc.hyperliquid.mid, 'USD', hl),
    row('Backpack minus Hyperliquid', calc.basis.backpack_minus_hyperliquid, 'USD', `${bp} and ${hl}`),
    row('Difference', calc.basis.bps_of_hyperliquid, 'bps of Hyperliquid midpoint', `${bp} and ${hl}`),
  ];
}

// Render v1, kept so receipts saved before render versions still reproduce. It hashes
// the visual after the catalog validator, so a catalog change can break those receipts.
function buildRenderV1({ snapshots, calculation }) {
  const observed = Math.max(...Object.values(snapshots).map(snapshot => snapshot.observed_at_ms));
  const metric = (label, value, detail) => (value === null ? null : { label, value, detail });
  const visual = validateVisual({
    kind: 'data_grid',
    title: 'BTC perpetuals: Backpack and Hyperliquid',
    source: `Backpack public depth and Hyperliquid perpetual contexts. Decimal calculation ${calculation.calc_id} v${calculation.calc_version}.`,
    source_url: snapshots.backpack?.source_url,
    observed_at: new Date(observed).toISOString(),
    assumptions: 'Public snapshots, not fills or guaranteed executable prices. Polymarket prices are indicative and are not used in this calculation.',
    unit: 'USD',
    metrics: [metric('Difference', calculation.basis.bps_of_hyperliquid, 'bps of Hyperliquid midpoint'), metric('Backpack spread', calculation.backpack.spread_bps, 'bps of midpoint')].filter(Boolean),
    grid: {
      columns: [{ key: 'measure', label: 'Measure' }, { key: 'value', label: 'Value' }, { key: 'unit', label: 'Unit' }, { key: 'source', label: 'Source' }],
      records: calculationRecords(calculation, snapshots),
    },
  });
  if (!visual) throw new Error('Calculation table failed visual validation');
  return { book: snapshots.backpack?.card ?? null, macro: snapshots.hyperliquid?.card ?? null, market: snapshots.polymarket?.card ?? null, visual };
}

// Any change to buildRender's output for the same run must bump RENDER_VERSION and keep
// the previous renderer in `renderers`, so receipts it drew keep reproducing.
export const RENDER_VERSION = '4';

// Render v2, kept for receipts it drew. Pure. The hash covers only what this module builds; the
// catalog validates the visual when it is drawn (runEvents), so a catalog change cannot alter a saved hash.
function buildRenderV2({ snapshots, calculation }) {
  const observed = Math.max(...Object.values(snapshots).map(snapshot => snapshot.observed_at_ms));
  const metric = (label, value, detail) => (value === null ? null : { label, value, detail });
  const records = calculationRecords(calculation, snapshots);
  for (const citation of citationsFromV2(snapshots)) {
    if (citation.freshness === 'unknown' && citation.role !== 'polymarket') {
      records.push({ measure: `${citation.role === 'hyperliquid' ? 'Hyperliquid' : citation.role} provider time`, value: 'Not reported; freshness unknown', unit: 'local receipt time only', source: citation.source_url });
    }
  }
  const visual = {
    kind: 'data_grid',
    title: 'BTC perpetuals: Backpack and Hyperliquid',
    source: `Backpack public depth and Hyperliquid perpetual contexts. Decimal calculation ${calculation.calc_id} v${calculation.calc_version}.`,
    source_url: snapshots.backpack?.source_url,
    observed_at: new Date(observed).toISOString(),
    assumptions: 'Public snapshots, not fills or guaranteed executable prices. Polymarket prices are indicative and are not used in this calculation.',
    unit: 'USD',
    metrics: [metric('Difference', calculation.basis.bps_of_hyperliquid, 'bps of Hyperliquid midpoint'), metric('Backpack spread', calculation.backpack.spread_bps, 'bps of midpoint')].filter(Boolean),
    grid: {
      columns: [{ key: 'measure', label: 'Measure' }, { key: 'value', label: 'Value' }, { key: 'unit', label: 'Unit' }, { key: 'source', label: 'Source' }],
      records,
    },
  };
  if (!validateVisual(visual)) throw new Error('Calculation table failed visual validation');
  return { book: snapshots.backpack?.card ?? null, macro: snapshots.hyperliquid?.card ?? null, market: snapshots.polymarket?.card ?? null, visual };
}

// Render v3, kept for receipts it drew: v2's table plus the Backpack book age, every policy check
// that fired, the USDC = USD assumption, and a note when the Hyperliquid card shows mark because
// there is no mid.
function buildRenderV3({ snapshots, calculation }) {
  const base = buildRenderV2({ snapshots, calculation });
  const records = [...base.visual.grid.records];
  const bp = snapshots.backpack?.source_url, hl = snapshots.hyperliquid?.source_url;
  if (calculation.backpack?.book_age_ms !== undefined) {
    records.push({ measure: 'Backpack book age', value: calculation.backpack.book_age_ms === null ? 'Unknown' : String(calculation.backpack.book_age_ms), unit: `ms at receipt (limit ${POLICY.max_book_age_ms})`, source: bp });
  }
  for (const flag of calculation.flags ?? []) records.push({ measure: 'Check', value: flag, unit: 'policy check, not a market fact', source: `${bp} and ${hl}` });
  const card = Array.isArray(snapshots.hyperliquid?.card?.quotes) ? snapshots.hyperliquid.card.quotes.find(item => item.symbol === 'BTC') : null;
  if (calculation.hyperliquid?.mid === null && card?.price_basis === 'mark') {
    records.push({ measure: 'Hyperliquid card price', value: 'Shows the mark price; no mid was reported, so no comparison was made', unit: '', source: hl });
  }
  const visual = { ...base.visual, assumptions: `${base.visual.assumptions} USDC is treated as 1 USD in the difference.`, grid: { ...base.visual.grid, records } };
  if (!validateVisual(visual)) throw new Error('Calculation table failed visual validation');
  return { ...base, visual };
}

// Exact decimal text without trailing zeros: 75855.50000000 -> 75855.5. Still exact.
const trimDecimal = value => (typeof value === 'string' && /^-?\d+\.\d+$/.test(value) ? value.replace(/\.?0+$/, '') : value);
const withUnit = (value, unit) => (value === null || value === undefined ? 'Unavailable' : `${trimDecimal(String(value))} ${unit}`);
const clip = (text, max) => (text.length <= max ? text : `${text.slice(0, max - 1)}…`);

// Render v4 (2026-11-08, after the owner found v3's table unreadable): the figures as a two-column
// table, measure then value with a short unit. One sentence of finding and checks above it; two
// short caveats under it. Sources, their freshness and the time are the run receipt's one line
// (citations), so the card does not repeat them. Every figure is still the calculation's exact decimal.
export function buildRender({ snapshots, calculation }) {
  const { backpack: bp, hyperliquid: hl, basis } = calculation;
  const bps = basis.bps_of_hyperliquid;
  const finding = bps === null || bps === undefined
    ? `No comparison: ${calculation.reasons?.[0] ?? 'a required price is missing'}.`
    : compare(bps, '0') === 0 ? 'Backpack and Hyperliquid midpoints are level.'
      : `Backpack is ${trimDecimal(bps.replace(/^-/, ''))} bps ${compare(bps, '0') < 0 ? 'below' : 'above'} Hyperliquid's midpoint.`;
  const checks = (calculation.flags ?? []).map(flag => `Check: ${flag}.`);
  const age = bp?.book_age_ms;
  const card = Array.isArray(snapshots.hyperliquid?.card?.quotes) ? snapshots.hyperliquid.card.quotes.find(item => item.symbol === 'BTC') : null;
  const markNote = hl?.mid === null && card?.price_basis === 'mark' ? ['The Hyperliquid card shows the mark price; no mid was reported, so no comparison was made.'] : [];
  const metric = (label, value, detail) => (value === null || value === undefined ? null : { label, value: trimDecimal(String(value)), detail });
  const visual = {
    kind: 'data_grid',
    title: 'BTC perpetuals: Backpack vs Hyperliquid',
    summary: clip([finding, ...checks].join(' '), 600),
    source: `Calculation ${calculation.calc_id} v${calculation.calc_version}`,
    assumptions: clip([...markNote, 'Snapshots, not fills. USDC counted as 1 USD.'].join(' '), 500),
    unit: 'USD',
    // Seven fixed rows: no filter, sort or paging controls.
    compact: true,
    metrics: [metric('Difference', bps, 'bps of Hyperliquid midpoint'), metric('Backpack spread', bp?.spread_bps, 'bps of midpoint'), age === null || age === undefined || age < 0 ? null : { label: 'Book age', value: `${age} ms`, detail: 'Backpack, at receipt' }].filter(Boolean),
    grid: {
      columns: [{ key: 'measure', label: 'Measure' }, { key: 'value', label: 'Value' }],
      records: [
        { measure: 'Backpack bid', value: withUnit(bp?.best_bid, 'USDC') },
        { measure: 'Backpack ask', value: withUnit(bp?.best_ask, 'USDC') },
        { measure: 'Backpack midpoint', value: withUnit(bp?.mid, 'USDC') },
        { measure: 'Backpack spread', value: withUnit(bp?.spread_bps, 'bps') },
        { measure: 'Hyperliquid midpoint', value: withUnit(hl?.mid, 'USD') },
        { measure: 'Backpack − Hyperliquid', value: withUnit(basis.backpack_minus_hyperliquid, 'USD') },
        { measure: 'Difference', value: withUnit(bps, 'bps') },
      ],
    },
  };
  if (!validateVisual(visual)) throw new Error('Calculation table failed visual validation');
  return { book: snapshots.backpack?.card ?? null, macro: snapshots.hyperliquid?.card ?? null, market: snapshots.polymarket?.card ?? null, visual };
}

export const renderers = new Map([['1', buildRenderV1], ['2', buildRenderV2], ['3', buildRenderV3], [RENDER_VERSION, buildRender]]);

// A JS number is offered to the model only when it equals the decimal exactly.
function exactNumber(value) {
  if (!isDecimal(value)) return undefined;
  const number = Number(value), text = String(number);
  return isDecimal(text) && compare(text, value) === 0 ? number : undefined;
}

function figuresFrom(calculation) {
  const decimals = {
    backpack_best_bid: calculation.backpack.best_bid,
    backpack_best_ask: calculation.backpack.best_ask,
    backpack_mid: calculation.backpack.mid,
    backpack_spread_bps: calculation.backpack.spread_bps,
    hyperliquid_mid: calculation.hyperliquid.mid,
    backpack_minus_hyperliquid: calculation.basis.backpack_minus_hyperliquid,
    difference_bps: calculation.basis.bps_of_hyperliquid,
  };
  const figures = {};
  for (const [key, value] of Object.entries(decimals)) {
    const number = exactNumber(value);
    if (number !== undefined) figures[key] = number;
  }
  return { figures, figures_decimal: decimals };
}

function polymarketFigures(calculation) {
  return calculation.polymarket.markets.map(market => ({
    question: market.question,
    outcomes: market.outcomes.map(outcome => ({ label: outcome.label, price: exactNumber(outcome.price) ?? null, price_decimal: outcome.price })),
  }));
}

// Render v2's citation reading, frozen so v2 receipts keep their hash.
const citationsFromV2 = snapshots => Object.entries(snapshots).map(([role, snapshot]) => ({
  role, source_url: snapshot.source_url, freshness: snapshot.provider_time?.timestamp != null ? 'provider_reported' : 'unknown',
}));

// observed_at_ms is when this machine received the reply. Only a provider's own timestamp
// says how old the data was, and only once it is compared: 'provider_time_checked' (within
// the policy limit), 'provider_time_stale' (over it) or 'unknown' (no usable provider time).
function freshnessOf(snapshot) {
  const timeMs = providerTimeMs(snapshot.provider_time);
  if (timeMs === null) return { freshness: 'unknown', provider_age_ms: null };
  const age = snapshot.observed_at_ms - timeMs;
  return { freshness: age > POLICY.max_book_age_ms || age < -POLICY.max_future_ms ? 'provider_time_stale' : 'provider_time_checked', provider_age_ms: age };
}

const citationsFrom = snapshots => Object.entries(snapshots).map(([role, snapshot]) => ({
  role, snapshot_id: snapshot.id, source_id: snapshot.source_id, source_url: snapshot.source_url, observed_at_ms: snapshot.observed_at_ms,
  provider_time: snapshot.provider_time ?? null, ...freshnessOf(snapshot),
  units: snapshot.units, coverage: snapshot.coverage, truncated: snapshot.truncated, errors: snapshot.errors,
}));

function payloadFrom({ runId, snapshots, calculation, render, receipt }) {
  return {
    kind: 'research_run',
    schema: 'research-run/v1',
    run_id: runId,
    committed: Boolean(receipt),
    receipt_id: receipt?.id ?? null,
    ...figuresFrom(calculation),
    polymarket: polymarketFigures(calculation),
    comparable: calculation.basis.comparable,
    reasons: calculation.reasons,
    flags: calculation.flags ?? [],
    calculation: { id: calculation.calc_id, version: calculation.calc_version },
    citations: citationsFrom(snapshots),
    freshness_unknown: citationsFrom(snapshots).filter(citation => citation.freshness === 'unknown').map(citation => citation.role),
    render,
    note: 'Public snapshots, not fills. Polymarket prices are indicative, not calibrated probabilities.',
  };
}

// What the model sees: figures, citations and a handle. The cards and raw books stay out of its context.
export function modelEnvelope(payload) {
  const { render, ...envelope } = payload;
  return { ...envelope, evidence_handle: `runs/${payload.run_id}` };
}

// Pure. Ordered events the existing client already draws, then the save state.
export function runEvents(payload, verification = null) {
  const events = [];
  if (payload.render?.book) events.push({ type: 'book', data: payload.render.book });
  if (payload.render?.macro) events.push({ type: 'macro', data: payload.render.macro });
  if (payload.render?.market) events.push({ type: 'market', data: payload.render.market });
  const visual = payload.render?.visual ? validateVisual(payload.render.visual) : null;
  if (visual) {
    const patches = [], snapshots = [...visualSpecStream(visual, patch => patches.push(patch))];
    snapshots.forEach((spec, index) => events.push({ type: 'ui_spec', stream_id: `run-${payload.run_id}`, partial: index < snapshots.length - 1, spec, patch: patches[index] }));
  }
  events.push({ type: 'run_receipt', data: { run_id: payload.run_id, committed: payload.committed, receipt_id: payload.receipt_id, comparable: payload.comparable, reasons: payload.reasons, flags: payload.flags ?? [], citations: payload.citations, ...(verification ?? {}) } });
  return events;
}

function verifyStored(stored) {
  const mismatches = [];
  for (const [role, snapshot] of Object.entries(stored.snapshots)) {
    if (!snapshotIntact(snapshot)) mismatches.push(`snapshot:${role}`);
  }
  const { calculation, receipt } = stored;
  const calculate = calculations.get(`${calculation.calc_id}@${calculation.calc_version}`);
  if (!calculate) return { recomputed: null, render: null, mismatches: [...mismatches, 'calculation:unknown-version'] };
  const recomputed = calculate(stored.snapshots);
  const renderer = renderers.get(receipt?.render_version ?? '1');
  if (!renderer) return { recomputed, render: null, mismatches: [...mismatches, 'render:unknown-version'] };
  const render = renderer({ snapshots: stored.snapshots, calculation: recomputed });
  if (canonicalJson(recomputed) !== canonicalJson(calculation.output)) mismatches.push('calculation:output');
  if (sha256(canonicalJson(recomputed)) !== receipt?.output_sha256) mismatches.push('receipt:output_sha256');
  if (sha256(canonicalJson(render)) !== receipt?.render_sha256) mismatches.push('receipt:render_sha256');
  const { id: receiptId, ...receiptBody } = receipt ?? {};
  if (!receipt || receiptId !== sha256(canonicalJson(receiptBody))) mismatches.push('receipt:id');
  if (canonicalJson([...Object.values(stored.snapshots).map(snapshot => snapshot.id)].sort()) !== canonicalJson([...(receipt?.snapshot_ids ?? [])].sort())) mismatches.push('receipt:snapshot_ids');
  return { recomputed, render, mismatches };
}

export function createVenueCompare({ home, fetchImpl = fetch, now = () => Date.now() }) {
  const store = openRunStore({ home, now });

  async function execute({ threadId, question, args, signal }) {
    const query = args.polymarket_query?.trim() || DEFAULT_POLYMARKET_QUERY;
    const sources = [backpackSource(fetchImpl, now, signal), hyperliquidSource(fetchImpl, now, signal), polymarketSource(fetchImpl, now, query, signal)];
    const runId = store.createRun({ threadId, question, tool: 'compare_venue_prices', args, limits: LIMITS });
    try {
      const results = await runBoundedBatch(sources, { signal });
      const snapshots = {};
      for (const [index, result] of results.entries()) {
        snapshots[result.role] = result.value ?? failedSnapshot(sources[index], result.error, now);
        store.addSnapshot(runId, result.role, snapshots[result.role]);
      }
      const calculation = calculateVenueCompare(snapshots);
      const render = buildRender({ snapshots, calculation });
      // The commit is synchronous, so nothing runs between this check and the save. Today no
      // await separates the batch from here (the batch race already rejects on Stop), so no
      // test can reach this line; it guards against an await being added later.
      signal?.throwIfAborted();
      const receipt = store.commit(runId, { calculation, render, renderVersion: RENDER_VERSION });
      return payloadFrom({ runId, snapshots, calculation, render, receipt });
    } catch (error) {
      store.fail(runId, signal?.aborted ? `Stopped before saving: ${error?.message ?? error}` : error.message);
      throw error;
    }
  }

  // `signal` is the asking request's Stop: once it fires, the run is never saved.
  function tool({ threadId = null, question, signal }) {
    return {
      name: 'compare_venue_prices',
      title: 'Compare BTC across venues',
      description: 'Read Backpack and Hyperliquid BTC perpetual prices and Polymarket markets in one bounded batch, save pinned evidence, and return exact decimal figures with citations. Read-only. The cards are shown to the user. State figures only through their value references.',
      inputSchema: { type: 'object', properties: { polymarket_query: { type: 'string', minLength: 1, maxLength: 120 } }, additionalProperties: false },
      handler: args => execute({ threadId, question, args, signal }),
    };
  }

  // Never relabels an unsaved run as saved, and reports a mismatch instead of hiding it.
  function reopen(runId) {
    const stored = store.readRun(runId);
    const { run, snapshots, calculation, receipt } = stored;
    if (run.status !== 'committed') {
      const payload = { run_id: runId, committed: false, receipt_id: null, comparable: false, reasons: [run.failure ?? 'This run was not saved'], citations: citationsFrom(snapshots) };
      return { run, snapshots, calculation: null, receipt: null, reproduced: false, mismatches: [], events: runEvents(payload, { reproduced: false, status: run.status }) };
    }
    const { recomputed, render, mismatches } = verifyStored(stored);
    const reproduced = mismatches.length === 0;
    const payload = payloadFrom({ runId, snapshots, calculation: recomputed ?? calculation.output, render: reproduced ? render : null, receipt });
    return { run, snapshots, calculation: calculation.output, receipt, reproduced, mismatches, events: runEvents(payload, { reproduced, mismatches, status: run.status }) };
  }

  return { tool, reopen, close: store.close };
}
