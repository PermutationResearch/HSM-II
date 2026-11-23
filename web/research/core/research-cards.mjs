// Research cards (2026-11-08, slice 1): a card is a stored, versioned spec, not a drawing. The spec names a data
// source from a closed list with its parameters, a view from that source's allowed kinds, where the card lives (this
// conversation or a named dashboard) and how it refreshes. The chat creates and edits specs; the server re-reads the
// source and builds the visual, so the model never writes a number into a card and a card cannot carry code.
//
// Versions are append-only: every edit, move or undo is a new version, so an earlier card can be reopened as it was.
// Health (last good read, last error) is the one mutable record, kept apart. A card whose source fails renders as
// dead with the age of its last good read and no figures; a frozen card renders the snapshot taken when it was frozen.
import { chmodSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { randomUUID } from 'node:crypto';
import { validateVisual } from './json-runtime/visual-catalog.mjs';
import { HL_INTERVAL_SECONDS, resolveCoin } from '../sources/hyperliquid-candles/hyperliquid-candles.mjs';
import { checkTicker } from '../sources/kalshi/kalshi.mjs';
import { MORPHO_CHAINS, checkMarketId } from '../sources/morpho/morpho.mjs';

export const CARD_SCHEMA = 'research-card/v1';
const CARD_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const DAY = 86400;
const MIN_INTERVAL_MINUTES = 5;

const iso = seconds => new Date(seconds * 1000).toISOString();
const day = seconds => iso(seconds).slice(0, 10);
const utc = seconds => `${iso(seconds).slice(0, 16).replace('T', ' ')} UTC`;
const finite = Number.isFinite;
const pick = (value, allowed, fallback) => (allowed.includes(value) ? value : fallback);
const MAX_POINTS = 1000;
// A chart holds at most 1000 points. A longer series keeps its whole range by taking every nth row (always the first
// and the last) instead of dropping its start; the card says so.
export function thinRows(rows, max = MAX_POINTS) {
  if (rows.length <= max) return { rows, step: 1 };
  const step = Math.ceil((rows.length - 1) / (max - 1)), kept = rows.filter((_, i) => i % step === 0);
  if (kept.at(-1) !== rows.at(-1)) kept.push(rows.at(-1));
  return { rows: kept.slice(-max), step };
}
const sampled = step => (step > 1 ? `Every ${step}th daily value is drawn so the whole range fits; the newest value is always shown.` : undefined);

// The closed list of sources. Each maps checked parameters to one existing read-only tool, lists the views it can be
// drawn as, says how old a read may be before the card is marked stale, and builds the visual from the tool's payload.
export const CARD_SOURCES = Object.freeze({
  macro_board: {
    label: 'Hyperliquid macro board', tool: 'get_macro_board', views: ['table', 'bar'], maxAgeSeconds: 15 * 60,
    params: () => ({}), args: () => ({}),
    rows: payload => (payload.quotes || []).filter(q => q.status === 'available' && finite(q.price)),
    visual(payload, view) {
      const quotes = this.rows(payload);
      if (view === 'bar') return { kind: 'bar', unit: '%', orientation: 'horizontal', rows: quotes.filter(q => finite(q.change_pct)).map(q => ({ label: q.label, value: q.change_pct })) };
      return { kind: 'data_grid', unit: '', compact: true, rows: [], grid: { columns: [{ key: 'name', label: 'Instrument' }, { key: 'price', label: 'Price' }, { key: 'change', label: 'Change vs previous day' }],
        records: quotes.map(q => ({ name: q.label, price: q.price, change: finite(q.change_pct) ? `${q.change_pct >= 0 ? '+' : ''}${q.change_pct.toFixed(2)}%` : null })) } };
    },
  },
  crypto_price: {
    label: 'Coin Metrics daily price', tool: 'get_free_crypto_metrics', ageFromNewestRow: true, views: ['time_series', 'area', 'table'], maxAgeSeconds: 3 * DAY,
    params(p) {
      if (typeof p.asset !== 'string' || !/^[a-z0-9]{2,12}$/.test(p.asset)) throw new Error('asset must be a lowercase Coin Metrics asset id such as btc');
      return { asset: p.asset, range: pick(p.range, ['3m', '1y', '5y', 'max'], '1y') };
    },
    args(p, nowSeconds) {
      const days = { '3m': 92, '1y': 366, '5y': 1827, max: 5000 }[p.range];
      return { asset: p.asset, metrics: ['PriceUSD'], limit: 5000, start_time: iso(Math.max(1230768000, nowSeconds - days * DAY)).slice(0, 10) };
    },
    rows: payload => (payload.rows || []).map(r => ({ at: Math.floor(Date.parse(r.time) / 1000), value: Number(r.values?.PriceUSD) })).filter(r => finite(r.at) && finite(r.value)),
    visual(payload, view) {
      const rows = this.rows(payload);
      if (view === 'table') return { kind: 'data_grid', unit: 'USD', rows: [], grid: { columns: [{ key: 'day', label: 'Day' }, { key: 'price', label: 'Price (USD)' }], records: rows.slice(-1000).reverse().map(r => ({ day: iso(r.at).slice(0, 10), price: r.value })) } };
      const thin = thinRows(rows);
      return { kind: view, unit: 'USD', summary: sampled(thin.step), rows: thin.rows.map(r => ({ at: r.at, label: day(r.at), value: r.value })) };
    },
  },
  chain_tvl: {
    label: 'DefiLlama chain TVL', tool: 'get_free_chain_tvl', ageFromNewestRow: true, views: ['time_series', 'area', 'bar'], maxAgeSeconds: 3 * DAY,
    params(p) {
      const chain = pick(p.chain, ['Solana', 'Ethereum', 'BSC', 'Robinhood'], null);
      if (!chain) throw new Error('chain must be one of Solana, Ethereum, BSC, Robinhood');
      const days = Number.isInteger(p.days) ? Math.min(100, Math.max(2, p.days)) : 100;
      return { chain, days };
    },
    args: p => ({ chain: p.chain, limit: p.days }),
    rows: payload => (payload.rows || []).filter(r => finite(r.time) && finite(r.tvl_usd)).map(r => ({ at: r.time, value: r.tvl_usd })),
    visual(payload, view) {
      const rows = this.rows(payload);
      return { kind: view, unit: 'USD', rows: rows.map(r => ({ at: r.at, label: day(r.at), value: r.value })) };
    },
  },
  polymarket_history: {
    label: 'Polymarket outcome price history', tool: 'get_polymarket_price_history', ageFromNewestRow: true, views: ['time_series', 'area'], maxAgeSeconds: 2 * 3600,
    params(p) {
      if (typeof p.token_id !== 'string' || !/^[0-9]{1,78}$/.test(p.token_id)) throw new Error('token_id must be an outcome token id from search_polymarket');
      // The provider's hourly history rejects 3m and 1y; max returns what it keeps (about four weeks).
      return { token_id: p.token_id, interval: pick(p.interval, ['1d', '1w', '1m', 'max'], '1m') };
    },
    args: p => ({ token_id: p.token_id, interval: p.interval }),
    rows: payload => (payload.rows || []).filter(r => finite(r.time) && finite(r.price)).map(r => ({ at: r.time, value: r.price })),
    visual(payload, view) { const thin = thinRows(this.rows(payload)); return { kind: view, unit: 'outcome token price', summary: thin.step > 1 ? `Every ${thin.step}th price is drawn so the whole range fits.` : undefined, rows: thin.rows.map(r => ({ at: r.at, label: utc(r.at), value: r.value })) }; },
  },
  hyperliquid_candles: {
    label: 'Hyperliquid perpetual candles', tool: 'get_hyperliquid_candles', views: ['candlestick', 'time_series', 'area'], maxAgeSeconds: 2 * DAY, ageFromNewestRow: true,
    params(p) {
      return { coin: resolveCoin(p.coin), interval: pick(p.interval, Object.keys(HL_INTERVAL_SECONDS), '1d'), range: pick(p.range, ['1m', '3m', '1y', 'max'], '1y') };
    },
    args: p => ({ coin: p.coin, interval: p.interval, days: { '1m': 31, '3m': 92, '1y': 366, max: 1825 }[p.range] }),
    rows: payload => (payload.rows || []).filter(r => finite(r.time) && finite(r.close)).map(r => ({ at: r.time, value: r.close, open: r.open, high: r.high, low: r.low, close: r.close })),
    visual(payload, view) {
      const rows = this.rows(payload).slice(-1000), label = r => (payload.interval === '1d' ? day(r.at) : utc(r.at));
      if (view === 'candlestick') return { kind: 'candlestick', unit: '', rows: rows.map(r => ({ at: r.at, label: label(r), open: r.open, high: r.high, low: r.low, close: r.close })) };
      return { kind: view, unit: '', rows: rows.map(r => ({ at: r.at, label: label(r), value: r.value })) };
    },
  },
  morpho_rates: {
    label: 'Morpho borrow and supply rates', tool: 'get_morpho_market_history', views: ['time_series'], maxAgeSeconds: 2 * DAY, ageFromNewestRow: true,
    params: p => ({ market_id: checkMarketId(p.market_id), chain: pick(p.chain, Object.keys(MORPHO_CHAINS), 'robinhood'), range: pick(p.range, ['1m', '3m', '1y'], '3m') }),
    args: p => ({ market_id: p.market_id, chain: p.chain, days: { '1m': 31, '3m': 92, '1y': 366 }[p.range], interval: 'DAY' }),
    rows: payload => (payload.rows || []).filter(r => finite(r.time) && finite(r.borrow_apy) && finite(r.supply_apy)).map(r => ({ at: r.time, value: r.borrow_apy, after: r.supply_apy })),
    visual(payload) {
      const pct = v => Math.round(v * 10000) / 100;
      const summary = payload.current?.rate_meaningful === false ? `This market is ${payload.current.flags.map(f => f.replace('_', ' ')).join(' and ')}: its rate is set by the interest curve, not by demand.` : undefined;
      return { kind: 'time_series', unit: '% APY', summary, series_names: ['Borrow APY', 'Supply APY'], rows: this.rows(payload).map(r => ({ at: r.at, label: day(r.at), value: pct(r.value), after: pct(r.after) })) };
    },
  },
  morpho_markets: {
    label: 'Morpho lending markets', tool: 'list_morpho_markets', views: ['data_grid'], maxAgeSeconds: 2 * 3600,
    params(p) {
      const symbol = v => {
        if (v === undefined || v === null || v === '') return null;
        if (!/^[A-Za-z0-9._-]{1,20}$/.test(String(v))) throw new Error('collateral and loan must be token symbols such as NVDA or USDG');
        return String(v);
      };
      return { chain: pick(p.chain, Object.keys(MORPHO_CHAINS), 'robinhood'), collateral: symbol(p.collateral), loan: symbol(p.loan) };
    },
    args: p => ({ chain: p.chain, ...(p.collateral ? { collateral: p.collateral } : {}), ...(p.loan ? { loan: p.loan } : {}), limit: 30 }),
    rows: payload => payload.markets || [],
    visual(payload) {
      const pct = v => (finite(v) ? `${(v * 100).toFixed(2)}%` : null);
      const usd = v => (finite(v) ? '$' + (v >= 1e6 ? `${(v / 1e6).toFixed(1)}M` : v >= 1e3 ? `${(v / 1e3).toFixed(1)}K` : String(Math.round(v))) : null);
      return { kind: 'data_grid', unit: '', compact: true, rows: [], grid: { columns: [{ key: 'pair', label: 'Collateral / loan' }, { key: 'supplied', label: 'Supplied' }, { key: 'borrow', label: 'Borrow APY' }, { key: 'supply', label: 'Supply APY' }, { key: 'util', label: 'Utilization' }, { key: 'flag', label: 'Rate' }],
        records: payload.markets.map(m => ({ pair: `${m.collateral}/${m.loan}`, supplied: usd(m.supply_usd), borrow: pct(m.borrow_apy), supply: pct(m.supply_apy), util: pct(m.utilization), flag: m.rate_meaningful ? 'market rate' : m.flags.map(f => f.replace('_', ' ')).join(', ') })) } };
    },
  },
  kalshi_history: {
    label: 'Kalshi price history', tool: 'get_kalshi_history', views: ['time_series', 'area'], maxAgeSeconds: 2 * DAY, ageFromNewestRow: true,
    params: p => ({ ticker: checkTicker(p.ticker), interval: pick(p.interval, ['1d', '1h'], '1d'), range: pick(p.range, ['1m', '3m', '1y'], '3m') }),
    args: p => ({ ticker: p.ticker, interval: p.interval, days: { '1m': 31, '3m': 92, '1y': 366 }[p.range] }),
    rows: payload => (payload.rows || []).filter(r => finite(r.time) && finite(r.price)).map(r => ({ at: r.time, value: r.price })),
    visual(payload, view) { return { kind: view, unit: '$ per Yes', rows: this.rows(payload).slice(-1000).map(r => ({ at: r.at, label: payload.interval === '1h' ? utc(r.at) : day(r.at), value: r.value })) }; },
  },
  kalshi_book: {
    label: 'Kalshi order book', tool: 'get_kalshi_book', views: ['ladder'], maxAgeSeconds: 60,
    params: p => ({ ticker: checkTicker(p.ticker) }),
    args: p => ({ ticker: p.ticker }),
    rows: payload => [...(payload.bids || []), ...(payload.asks || [])],
    book: payload => ({ bids: payload.bids || [], asks: payload.asks || [], best_bid: payload.best_bid ?? null, best_ask: payload.best_ask ?? null }),
  },
  venue_pair: {
    label: 'Polymarket vs Kalshi', tool: 'compare_prediction_venues', views: ['time_series', 'data_grid'], maxAgeSeconds: 15 * 60,
    params(p) {
      if (typeof p.polymarket_token_id !== 'string' || !/^[0-9]{1,78}$/.test(p.polymarket_token_id)) throw new Error('polymarket_token_id must be an outcome token id from search_polymarket');
      return { polymarket_token_id: p.polymarket_token_id, kalshi_ticker: checkTicker(p.kalshi_ticker, 'kalshi_ticker'), days: Number.isInteger(p.days) ? Math.min(Math.max(p.days, 2), 365) : 31 };
    },
    args: p => ({ polymarket_token_id: p.polymarket_token_id, kalshi_ticker: p.kalshi_ticker, days: p.days }),
    rows: payload => (payload.venues || []).filter(v => finite(v.midpoint) || finite(v.bid)),
    visual(payload, view) {
      const cents = v => (finite(v) ? `${+(v * 100).toFixed(1)}¢` : null), gap = finite(payload.gap_pp) ? `Kalshi minus Polymarket midpoint: ${payload.gap_pp >= 0 ? '+' : ''}${payload.gap_pp.toFixed(1)} pp.` : undefined;
      if (view === 'time_series' && (payload.history || []).length >= 2) return { kind: 'time_series', unit: '$ per Yes', summary: gap, series_names: ['Polymarket', 'Kalshi'], rows: payload.history.map(r => ({ at: r.at, label: r.label, value: r.polymarket, after: r.kalshi })) };
      return { kind: 'data_grid', unit: '', compact: true, summary: gap, rows: [], grid: { columns: [{ key: 'venue', label: 'Venue' }, { key: 'outcome', label: 'Outcome' }, { key: 'bid', label: 'Bid' }, { key: 'ask', label: 'Ask' }, { key: 'mid', label: 'Midpoint' }, { key: 'rules', label: 'Rule' }],
        records: payload.venues.map(v => ({ venue: v.venue, outcome: v.outcome, bid: cents(v.bid), ask: cents(v.ask), mid: cents(v.midpoint), rules: v.rules ? v.rules.slice(0, 300) : null })) } };
    },
  },
  backpack_book: {
    label: 'Backpack order book', tool: 'get_backpack_depth', views: ['ladder'], maxAgeSeconds: 60,
    params(p) {
      if (typeof p.symbol !== 'string' || !/^[A-Z0-9_.-]{2,40}$/.test(p.symbol)) throw new Error('symbol must be an exact Backpack market such as BTC_USDC');
      return { symbol: p.symbol };
    },
    args: p => ({ symbol: p.symbol }),
    rows: payload => [...(payload.bids || []), ...(payload.asks || [])],
    book: payload => ({ bids: payload.bids || [], asks: payload.asks || [], best_bid: payload.best_bid ?? null, best_ask: payload.best_ask ?? null }),
  },
  polymarket_book: {
    label: 'Polymarket order book', tool: 'get_polymarket_book', views: ['ladder'], maxAgeSeconds: 60,
    params(p) {
      if (typeof p.token_id !== 'string' || !/^[0-9]{1,78}$/.test(p.token_id)) throw new Error('token_id must be an outcome token id from search_polymarket');
      return { token_id: p.token_id };
    },
    args: p => ({ token_id: p.token_id }),
    rows: payload => [...(payload.bids || []), ...(payload.asks || [])],
    book: payload => ({ bids: payload.bids || [], asks: payload.asks || [], best_bid: payload.best_bid ?? null, best_ask: payload.best_ask ?? null }),
  },
});

const SCHEMA = `
CREATE TABLE IF NOT EXISTS cards(id TEXT PRIMARY KEY, thread_id TEXT, created_at_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS card_versions(
  card_id TEXT NOT NULL REFERENCES cards(id), version INTEGER NOT NULL, spec TEXT NOT NULL, reason TEXT NOT NULL,
  restored_from INTEGER, created_at_ms INTEGER NOT NULL, PRIMARY KEY(card_id, version));
CREATE TABLE IF NOT EXISTS card_snapshots(
  card_id TEXT NOT NULL, version INTEGER NOT NULL, payload TEXT NOT NULL, observed_at INTEGER, PRIMARY KEY(card_id, version),
  FOREIGN KEY(card_id, version) REFERENCES card_versions(card_id, version));
CREATE TABLE IF NOT EXISTS card_health(card_id TEXT PRIMARY KEY REFERENCES cards(id), last_good_at INTEGER, last_error TEXT, last_error_at INTEGER);
CREATE TRIGGER IF NOT EXISTS card_versions_no_update BEFORE UPDATE ON card_versions BEGIN SELECT RAISE(ABORT,'card versions are immutable'); END;
CREATE TRIGGER IF NOT EXISTS card_versions_no_delete BEFORE DELETE ON card_versions BEGIN SELECT RAISE(ABORT,'card versions are retained'); END;
CREATE TRIGGER IF NOT EXISTS card_snapshots_no_update BEFORE UPDATE ON card_snapshots BEGIN SELECT RAISE(ABORT,'card snapshots are immutable'); END;
CREATE TRIGGER IF NOT EXISTS card_snapshots_no_delete BEFORE DELETE ON card_snapshots BEGIN SELECT RAISE(ABORT,'card snapshots are retained'); END;
CREATE TRIGGER IF NOT EXISTS cards_no_delete BEFORE DELETE ON cards BEGIN SELECT RAISE(ABORT,'cards are retained'); END;`;

function checkTitle(title) {
  const text = typeof title === 'string' ? title.trim() : '';
  if (!text || text.length > 120) throw new Error('title must be 1–120 characters');
  return text;
}
function checkDashboard(name) {
  if (name === null || name === undefined || name === '') return null;
  const text = String(name).trim();
  if (!/^[\p{L}\p{N} &'._-]{1,60}$/u.test(text)) throw new Error('dashboard must be a plain name of up to 60 characters');
  return text;
}
function checkRefresh(refresh) {
  const policy = pick(refresh?.policy, ['on_open', 'interval', 'frozen'], 'on_open');
  if (policy !== 'interval') return { policy };
  const minutes = Number(refresh.minutes);
  if (!Number.isInteger(minutes) || minutes < MIN_INTERVAL_MINUTES || minutes > 1440) throw new Error(`interval refresh needs whole minutes from ${MIN_INTERVAL_MINUTES} to 1440`);
  return { policy, minutes };
}

/** Check a full spec; returns the normalised spec or throws with a reason the model can act on. */
export function checkCardSpec(input, nowSeconds) {
  const source = CARD_SOURCES[input?.source];
  if (!source) throw new Error(`source must be one of ${Object.keys(CARD_SOURCES).join(', ')}`);
  const view = input.view ?? source.views[0];
  if (!source.views.includes(view)) throw new Error(`view for ${input.source} must be one of ${source.views.join(', ')}`);
  const params = source.params(input.params && typeof input.params === 'object' ? input.params : {});
  source.args(params, nowSeconds);
  const position = Number.isInteger(input.position) && input.position >= 0 && input.position <= 999 ? input.position : 0;
  return { schema: CARD_SCHEMA, title: checkTitle(input.title), source: input.source, params, view, refresh: checkRefresh(input.refresh), dashboard: checkDashboard(input.dashboard), position, ...(input.removed === true ? { removed: true } : {}) };
}

export function createResearchCards({ home, runTool, now = () => Date.now() }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'research-cards.sqlite');
  const db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec('PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;');
  db.exec(SCHEMA);
  const nowSeconds = () => Math.floor(now() / 1000);

  function inTransaction(work) {
    db.exec('BEGIN IMMEDIATE');
    try { const result = work(); db.exec('COMMIT'); return result; } catch (error) { db.exec('ROLLBACK'); throw error; }
  }
  function current(cardId) {
    if (typeof cardId !== 'string' || !CARD_ID.test(cardId)) throw new Error('Unknown card');
    const row = db.prepare('SELECT v.*, c.thread_id FROM card_versions v JOIN cards c ON c.id=v.card_id WHERE v.card_id=? ORDER BY v.version DESC LIMIT 1').get(cardId);
    if (!row) throw new Error('Unknown card');
    return { ...row, spec: JSON.parse(row.spec) };
  }
  function versionRow(cardId, version) {
    const row = db.prepare('SELECT * FROM card_versions WHERE card_id=? AND version=?').get(cardId, version);
    return row ? { ...row, spec: JSON.parse(row.spec) } : null;
  }

  // Read the source and build the visual. Throws when the source fails or returns no usable rows: that is the
  // honesty gate for saving, and the dead state for rendering.
  async function read(spec, signal) {
    const source = CARD_SOURCES[spec.source];
    const payload = await runTool(source.tool, source.args(spec.params, nowSeconds()), signal);
    if (!payload || payload.error) throw new Error(String(payload?.error || 'The source returned nothing'));
    const rows = source.rows(payload);
    if (!rows.length) throw new Error('The source returned no usable rows for these parameters');
    return payload;
  }
  function build(spec, payload) {
    const source = CARD_SOURCES[spec.source];
    if (spec.view === 'ladder') return { visual: null, book: source.book(payload) };
    const raw = source.visual(payload, spec.view);
    const visual = validateVisual({ ...raw, title: spec.title, source: payload.source || source.label, observed_at: finite(payload.observed_at) ? utc(payload.observed_at) : undefined, assumptions: typeof payload.note === 'string' ? payload.note.slice(0, 500) : undefined });
    if (!visual) throw new Error('The source data does not fit this view');
    return { visual, book: null };
  }
  function health(cardId) { return db.prepare('SELECT last_good_at, last_error, last_error_at FROM card_health WHERE card_id=?').get(cardId) || { last_good_at: null, last_error: null, last_error_at: null }; }
  function markGood(cardId, at) { db.prepare('INSERT INTO card_health(card_id,last_good_at,last_error,last_error_at) VALUES(?,?,NULL,NULL) ON CONFLICT(card_id) DO UPDATE SET last_good_at=excluded.last_good_at').run(cardId, at); }
  function markBad(cardId, error) { db.prepare('INSERT INTO card_health(card_id,last_error,last_error_at) VALUES(?,?,?) ON CONFLICT(card_id) DO UPDATE SET last_error=excluded.last_error, last_error_at=excluded.last_error_at').run(cardId, String(error).slice(0, 300), nowSeconds()); }

  function payloadOf(row, spec, built, observedAt, status, extra = {}) {
    const source = CARD_SOURCES[spec.source], at = nowSeconds();
    return { kind: 'research_card', card: { id: row.card_id, version: row.version, thread_id: row.thread_id ?? null, title: spec.title, source: spec.source, source_label: source.label, params: spec.params, view: spec.view,
      refresh: spec.refresh, dashboard: spec.dashboard, position: spec.position, status, observed_at: observedAt ?? null, age_seconds: finite(observedAt) ? Math.max(0, at - observedAt) : null,
      max_age_seconds: source.maxAgeSeconds, rendered_at: at, ...extra }, visual: built?.visual ?? null, book: built?.book ?? null };
  }

  /** Render the current (or a given) version: frozen from its snapshot, otherwise from a fresh read. */
  async function render(cardId, { version, signal } = {}) {
    const head = current(cardId);
    const row = version === undefined ? head : { ...versionRow(cardId, version), thread_id: head.thread_id };
    if (!row?.spec) throw new Error('Unknown card version');
    const spec = row.spec;
    if (spec.removed) return payloadOf(row, spec, null, null, 'removed');
    if (spec.refresh.policy === 'frozen') {
      const snap = db.prepare('SELECT payload, observed_at FROM card_snapshots WHERE card_id=? AND version<=? ORDER BY version DESC LIMIT 1').get(cardId, row.version);
      if (!snap) return payloadOf(row, spec, null, null, 'dead', { error: 'No frozen snapshot is stored for this card' });
      return payloadOf(row, spec, build(spec, JSON.parse(snap.payload)), snap.observed_at, 'frozen');
    }
    try {
      const payload = await read(spec, signal);
      const source = CARD_SOURCES[spec.source];
      // A history is as fresh as its newest value, not as the moment it was fetched.
      const newest = source.ageFromNewestRow ? Math.max(...source.rows(payload).map(r => r.at)) : NaN;
      const observedAt = finite(newest) ? newest : finite(payload.observed_at) ? payload.observed_at : nowSeconds();
      const built = build(spec, payload);
      markGood(cardId, observedAt);
      const age = nowSeconds() - observedAt;
      return payloadOf(row, spec, built, observedAt, age > CARD_SOURCES[spec.source].maxAgeSeconds ? 'stale' : 'live');
    } catch (error) {
      if (signal?.aborted) throw error;
      markBad(cardId, error.message);
      const h = health(cardId);
      // Dead: no figures, only what failed and how old the last good read is.
      return payloadOf(row, spec, null, null, 'dead', { error: String(error.message).slice(0, 300), last_good_at: h.last_good_at, last_good_age_seconds: finite(h.last_good_at) ? nowSeconds() - h.last_good_at : null });
    }
  }

  // Save a version after its data has been read and drawn successfully. Frozen versions keep the payload they froze.
  async function saveVersion({ cardId, threadId, spec, reason, restoredFrom = null, signal }) {
    const payload = spec.removed ? null : await read(spec, signal);
    if (payload) build(spec, payload);
    return inTransaction(() => {
      if (!cardId) { cardId = randomUUID(); db.prepare('INSERT INTO cards(id,thread_id,created_at_ms) VALUES(?,?,?)').run(cardId, threadId ?? null, now()); }
      const next = (db.prepare('SELECT MAX(version) AS v FROM card_versions WHERE card_id=?').get(cardId).v ?? 0) + 1;
      db.prepare('INSERT INTO card_versions(card_id,version,spec,reason,restored_from,created_at_ms) VALUES(?,?,?,?,?,?)').run(cardId, next, JSON.stringify(spec), reason, restoredFrom, now());
      if (spec.refresh.policy === 'frozen') db.prepare('INSERT INTO card_snapshots(card_id,version,payload,observed_at) VALUES(?,?,?,?)').run(cardId, next, JSON.stringify(payload), finite(payload.observed_at) ? payload.observed_at : nowSeconds());
      if (payload) markGood(cardId, finite(payload.observed_at) ? payload.observed_at : nowSeconds());
      return { cardId, version: next };
    });
  }

  async function create(input, { threadId, signal } = {}) {
    const spec = checkCardSpec(input, nowSeconds());
    const { cardId } = await saveVersion({ threadId, spec, reason: 'created', signal });
    return render(cardId, { signal });
  }

  async function update(input, { signal } = {}) {
    const head = current(input?.card_id);
    if (input.undo === true) {
      const target = (head.restored_from ?? head.version) - 1;
      const previous = target >= 1 ? versionRow(head.card_id, target) : null;
      if (!previous) throw new Error('Nothing to undo: this is the first version of the card');
      await saveVersion({ cardId: head.card_id, spec: previous.spec, reason: `undo to version ${target}`, restoredFrom: target, signal });
      return render(head.card_id, { signal });
    }
    if (head.spec.removed && input.remove !== true) throw new Error('This card is removed; undo to bring it back first');
    if (input.remove === true) {
      if (head.spec.removed) throw new Error('This card is already removed');
      await saveVersion({ cardId: head.card_id, spec: { ...head.spec, removed: true }, reason: 'removed', signal });
      return render(head.card_id, { signal });
    }
    const { removed: _removed, ...live } = head.spec;
    const merged = { ...live, ...Object.fromEntries(['title', 'view', 'refresh', 'dashboard', 'position'].filter(k => Object.hasOwn(input, k)).map(k => [k, input[k]])),
      params: input.params && typeof input.params === 'object' ? { ...head.spec.params, ...input.params } : head.spec.params };
    if (Object.hasOwn(input, 'source') && input.source !== head.spec.source) throw new Error('A card keeps its source; create a new card for a different source');
    const spec = checkCardSpec(merged, nowSeconds());
    if (JSON.stringify(spec) === JSON.stringify(head.spec)) throw new Error('Nothing changed');
    const changed = ['title', 'params', 'view', 'refresh', 'dashboard', 'position', 'removed'].filter(k => JSON.stringify(spec[k]) !== JSON.stringify(head.spec[k]));
    await saveVersion({ cardId: head.card_id, spec, reason: `changed ${changed.join(', ')}`, signal });
    return render(head.card_id, { signal });
  }

  function list({ dashboard, threadId } = {}) {
    const rows = db.prepare('SELECT v.card_id, v.version, v.spec, v.created_at_ms, c.thread_id FROM card_versions v JOIN cards c ON c.id=v.card_id WHERE v.version=(SELECT MAX(version) FROM card_versions WHERE card_id=v.card_id) ORDER BY v.created_at_ms').all();
    const cards = rows.map(r => ({ id: r.card_id, version: r.version, thread_id: r.thread_id, ...JSON.parse(r.spec), updated_at_ms: r.created_at_ms })).filter(c => !c.removed);
    const name = checkDashboard(dashboard);
    const dashboards = [...cards.reduce((m, c) => (c.dashboard ? m.set(c.dashboard, (m.get(c.dashboard) || 0) + 1) : m), new Map())].map(([n, count]) => ({ name: n, cards: count }));
    const shown = name ? cards.filter(c => c.dashboard === name) : cards.filter(c => !threadId || c.thread_id === threadId || c.dashboard);
    shown.sort((a, b) => String(a.dashboard ?? '').localeCompare(String(b.dashboard ?? '')) || a.position - b.position || a.updated_at_ms - b.updated_at_ms);
    return { cards: shown.map(({ id, version, title, source, view, refresh, dashboard: d, position, thread_id }) => ({ id, version, title, source, view, refresh, dashboard: d, position, in_this_conversation: thread_id === threadId })), dashboards };
  }

  function history(cardId) {
    const head = current(cardId);
    return { id: head.card_id, versions: db.prepare('SELECT version, reason, restored_from, created_at_ms FROM card_versions WHERE card_id=? ORDER BY version').all(head.card_id) };
  }

  // A dashboard as one self-contained HTML file in <home>/published: every card rendered now, its figures inline, no
  // scripts or remote assets, so it opens offline and can be shared as a file. A dead card says so in place.
  async function publish(dashboard, { signal } = {}) {
    const name = checkDashboard(dashboard);
    if (!name) throw new Error('dashboard is required');
    const cards = list({ dashboard: name }).cards;
    if (!cards.length) throw new Error(`No cards on the dashboard ${name}`);
    const rendered = [];
    for (const c of cards) rendered.push(await render(c.id, { signal }));
    const esc = s => String(s ?? '').replace(/[&<>"']/g, ch => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[ch]);
    const num = v => (Number.isFinite(v) ? v.toLocaleString('en-US', { maximumSignificantDigits: 6 }) : '—');
    const chart = rows => {
      const pts = rows.filter(r => Number.isFinite(r.value));
      if (pts.length < 2) return '';
      const lo = Math.min(...pts.map(p => p.value)), hi = Math.max(...pts.map(p => p.value)), span = hi - lo || 1;
      const xy = pts.map((p, i) => `${(i / (pts.length - 1) * 600).toFixed(1)},${(150 - (p.value - lo) / span * 140 - 5).toFixed(1)}`).join(' ');
      return `<svg viewBox="0 0 600 150" role="img" aria-label="Line from ${esc(num(pts[0].value))} to ${esc(num(pts.at(-1).value))}"><polyline fill="none" stroke="#7aa2f7" stroke-width="1.6" points="${xy}"/></svg><p class="range">${esc(pts[0].label)} ${esc(num(pts[0].value))} → ${esc(pts.at(-1).label)} ${esc(num(pts.at(-1).value))} · low ${esc(num(lo))} · high ${esc(num(hi))}</p>`;
    };
    const body = rendered.map(p => {
      const c = p.card, head = `<h2>${esc(c.title)}</h2><p class="meta">${esc(c.source_label)} · ${esc(c.status)}${c.observed_at ? ` · data as of ${esc(new Date(c.observed_at * 1000).toISOString().replace('T', ' ').slice(0, 16))} UTC` : ''}</p>`;
      if (c.status === 'dead' || c.status === 'removed') return `<section class="dead">${head}<p>${esc(c.error || 'This card has no data.')}</p></section>`;
      if (p.book) return `<section>${head}<table><tr><th>Bid</th><th>Size</th><th>Ask</th><th>Size</th></tr>${Array.from({ length: Math.min(8, Math.max(p.book.bids.length, p.book.asks.length)) }, (_, i) => { const b = p.book.bids[i], a = p.book.asks[i], cell = (l, k) => esc(num(Array.isArray(l) ? l[k] : l?.[k === 0 ? 'price' : 'size'])); return `<tr><td>${b ? cell(b, 0) : ''}</td><td>${b ? cell(b, 1) : ''}</td><td>${a ? cell(a, 0) : ''}</td><td>${a ? cell(a, 1) : ''}</td></tr>`; }).join('')}</table></section>`;
      const grid = p.visual?.grid;
      if (grid?.columns?.length) return `<section>${head}<table><tr>${grid.columns.map(c => `<th>${esc(c.label)}</th>`).join('')}</tr>${(grid.records || []).slice(0, 30).map(r => `<tr>${grid.columns.map(c => `<td>${esc(typeof r[c.key] === 'number' ? num(r[c.key]) : r[c.key] ?? '—')}</td>`).join('')}</tr>`).join('')}</table>${p.visual?.assumptions ? `<p class="note">${esc(p.visual.assumptions)}</p>` : ''}</section>`;
      const rows = p.visual?.rows || [];
      return `<section>${head}${chart(rows)}<table><tr><th>${esc(p.visual?.x_label || 'Point')}</th><th>${esc(p.visual?.unit || 'Value')}</th></tr>${rows.slice(-8).map(r => `<tr><td>${esc(r.label)}</td><td>${esc(num(r.value))}</td></tr>`).join('')}</table>${p.visual?.assumptions ? `<p class="note">${esc(p.visual.assumptions)}</p>` : ''}</section>`;
    }).join('\n');
    const stamp = new Date(now()).toISOString(), html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${esc(name)} · research dashboard</title>
<style>:root{color-scheme:dark}body{margin:0 auto;max-width:760px;padding:24px 16px;background:#111;color:#ececec;font:14px/1.45 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}h1{font-size:20px}h2{font-size:15px;margin:0}section{border-top:1px solid #2c2a2e;padding:16px 0}.meta,.range,.note{color:#aaa;font-size:12px}table{border-collapse:collapse;font-variant-numeric:tabular-nums;font-size:12.5px}td,th{padding:2px 12px 2px 0;text-align:left}svg{width:100%;height:auto;margin-top:8px}.dead p{color:#ef7d8f}</style></head>
<body><h1>${esc(name)}</h1><p class="meta">Published ${esc(stamp.replace('T', ' ').slice(0, 16))} UTC · ${rendered.length} cards · a snapshot: figures do not refresh in this file</p>\n${body}</body></html>\n`;
    const dir = join(home, 'published');
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    const file = join(dir, `${name.replace(/[^\p{L}\p{N}._-]+/gu, '-').toLowerCase()}-${stamp.slice(0, 10)}.html`);
    writeFileSync(file, html, { mode: 0o600 });
    return { kind: 'published_dashboard', dashboard: name, path: file, cards: rendered.length, dead: rendered.filter(p => p.card.status === 'dead').length, bytes: Buffer.byteLength(html), published_at: Math.floor(now() / 1000),
      note: 'A static snapshot written in the workspace home (owner-only); it does not refresh and is not uploaded anywhere.' };
  }

  const viewList = Object.entries(CARD_SOURCES).map(([id, s]) => `${id} (${s.views.join('/')})`).join('; ');
  function tools({ threadId, signal } = {}) {
    return [
      { name: 'create_card', description: `Save a research card in this conversation: a stored spec that re-reads its source when opened, not a picture. Sources and views: ${viewList}. Params: crypto_price {asset, range 3m|1y|5y|max}; chain_tvl {chain, days}; polymarket_history {token_id, interval 1d|1w|1m|max}; hyperliquid_candles {coin such as BTC or xyz:JPY for USD/JPY, interval 1h|4h|1d, range 1m|3m|1y|max} (perpetual prices, not cash FX); kalshi_history {ticker, interval 1d|1h, range 1m|3m|1y}; morpho_rates {market_id, chain, range 1m|3m|1y}; morpho_markets {chain, collateral?, loan?}; kalshi_book {ticker}; venue_pair {polymarket_token_id, kalshi_ticker, days} (only for a pair whose rules you have read); backpack_book {symbol}; polymarket_book {token_id}; macro_board {}. The source is read first; if it fails or has no rows nothing is saved, so say what is missing instead. Refresh: on_open (default), interval with minutes ≥ ${MIN_INTERVAL_MINUTES}, or frozen. Put it on a dashboard only when asked; naming a dashboard creates it, so no list_cards first.`,
        inputSchema: { type: 'object', properties: { title: { type: 'string', maxLength: 120 }, source: { type: 'string', enum: Object.keys(CARD_SOURCES) }, params: { type: 'object' }, view: { type: 'string' }, refresh: { type: 'object', properties: { policy: { type: 'string', enum: ['on_open', 'interval', 'frozen'] }, minutes: { type: 'integer' } } }, dashboard: { type: 'string', maxLength: 60 } }, required: ['title', 'source'], additionalProperties: false },
        handler: input => create(input, { threadId, signal }).catch(error => ({ error: `${error.message}; nothing saved` })) },
      { name: 'update_card', description: 'Edit a saved card by id: title, params, view, refresh, dashboard (a name moves it there; null returns it to its conversation), position (order on a dashboard), remove:true to take it off its conversation or dashboard, or undo:true to restore the version before the current one (also brings back a removed card). Every change is a new version; the source cannot change.',
        inputSchema: { type: 'object', properties: { card_id: { type: 'string' }, title: { type: 'string', maxLength: 120 }, params: { type: 'object' }, view: { type: 'string' }, refresh: { type: 'object' }, dashboard: { type: ['string', 'null'], maxLength: 60 }, position: { type: 'integer', minimum: 0, maximum: 999 }, remove: { type: 'boolean' }, undo: { type: 'boolean' } }, required: ['card_id'], additionalProperties: false },
        handler: input => update(input, { signal }).catch(error => ({ error: `${error.message}; card unchanged` })) },
      { name: 'list_cards', description: 'List saved research cards (ids, titles, sources, views, dashboards) and the dashboards that exist. Pass dashboard to list one dashboard in order.',
        inputSchema: { type: 'object', properties: { dashboard: { type: 'string', maxLength: 60 } }, additionalProperties: false },
        handler: input => { try { return list({ dashboard: input?.dashboard, threadId }); } catch (error) { return { error: error.message }; } } },
      { name: 'remove_card', description: 'Remove a saved card by id from its conversation or dashboard (kept as a version; update_card with undo brings it back). Only when asked.',
        inputSchema: { type: 'object', properties: { card_id: { type: 'string' } }, required: ['card_id'], additionalProperties: false },
        handler: input => update({ card_id: input.card_id, remove: true }, { signal }).catch(error => ({ error: `${error.message}; card unchanged` })) },
      { name: 'move_card', description: 'Move a saved card onto a dashboard (by name, created if new) and to a position on it, or back to its conversation with dashboard null.',
        inputSchema: { type: 'object', properties: { card_id: { type: 'string' }, dashboard: { type: ['string', 'null'], maxLength: 60 }, position: { type: 'integer', minimum: 0, maximum: 999 } }, required: ['card_id'], additionalProperties: false },
        handler: input => update({ card_id: input.card_id, ...(Object.hasOwn(input, 'dashboard') ? { dashboard: input.dashboard } : {}), ...(Number.isInteger(input.position) ? { position: input.position } : {}) }, { signal }).catch(error => ({ error: `${error.message}; card unchanged` })) },
      { name: 'list_dashboards', description: 'List dashboards with their card counts and each card in order.',
        inputSchema: { type: 'object', properties: {}, additionalProperties: false },
        handler: () => { const all = list({}); return { kind: 'dashboards', dashboards: all.dashboards.map(d => ({ ...d, items: list({ dashboard: d.name }).cards.map(c => ({ id: c.id, title: c.title, source: c.source, position: c.position })) })) }; } },
      { name: 'publish_dashboard', description: 'Publish a dashboard as one self-contained HTML snapshot file in the workspace home (cards rendered now, figures inline, no scripts, opens offline). Nothing is uploaded. Only when asked.',
        inputSchema: { type: 'object', properties: { dashboard: { type: 'string', maxLength: 60 } }, required: ['dashboard'], additionalProperties: false },
        handler: input => publish(input.dashboard, { signal }).catch(error => ({ error: `${error.message}; nothing published` })) },
    ];
  }

  return { tools, render, create, update, list, history, publish, close: () => db.close() };
}
