// Coinalyze liquidations (2026-11-21): long and short liquidation volume per interval on perpetual futures, from
// Coinalyze's free API (https://api.coinalyze.net/v1/doc/, read 2026-11-21): Binance, Bybit, OKX and the other venues it
// lists, with daily history. Measured 2026-11-21: Coinalyze lists Hyperliquid markets (BTC.H) with open interest and
// price bars, but its liquidation history for them is empty, so a market that returns nothing is reported as no data,
// never as zero liquidations.
// The docs state: an `api_key` header, 40 calls a minute per key (429 with Retry-After), each symbol in a request costs
// one call, intraday intervals keep only the latest 1,500 to 2,000 points (older ones are deleted daily), daily points
// are kept, and the data is free to use with attribution. The key comes from COINALYZE_API_KEY or the file
// secrets/coinalyze-api-key in the research home; it is sent only to Coinalyze and never returned.
import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const BASE = 'https://api.coinalyze.net/v1';
const INTERVALS = Object.freeze({ '1min': 60, '5min': 300, '15min': 900, '30min': 1800, '1hour': 3600, '2hour': 7200, '4hour': 14400, '6hour': 21600, '12hour': 43200, daily: 86400 });
const KEPT_INTRADAY = 1500; // the low end of the 1,500 to 2,000 points the docs say an intraday interval keeps
const MAX_SYMBOLS = 8; // each symbol is one of the key's 40 calls a minute
// For all venues, the largest derivatives venues are read first (the eight-market cap would otherwise cut by list order).
const PRIORITY = ['binance', 'bybit', 'okx', 'bitget', 'deribit', 'bitmex', 'gate', 'htx', 'kraken', 'coinbase'];
const rank = venue => { const i = PRIORITY.findIndex(p => String(venue).toLowerCase().replace(/[^a-z0-9]/g, '').startsWith(p)); return i < 0 ? PRIORITY.length : i; };
// Within a venue its USDT-margined perpetual (usually the largest) comes first, then the coin-margined USD one.
const quoteRank = pair => (/USDT/i.test(pair) ? 0 : /USD(?!C)/i.test(pair) ? 1 : 2);
const PER_VENUE = 2; // so the eight-market cap spans venues instead of filling on one venue's many markets
const COIN = /^[A-Z0-9]{2,12}$/;
const num = v => (Number.isFinite(v) ? v : null);
const round = v => Math.round(v * 100) / 100;

export function coinalyzeKey(env = process.env) {
  if (typeof env.COINALYZE_API_KEY === 'string' && env.COINALYZE_API_KEY.trim()) return env.COINALYZE_API_KEY.trim();
  const home = env.RESEARCH_HOME || env.MARKET_DESK_HOME || join(homedir(), '.market-desk');
  try { return readFileSync(join(home, 'secrets', 'coinalyze-api-key'), 'utf8').trim() || null; } catch { return null; }
}

export function createCoinalyze({ fetchImpl = fetch, now = () => Date.now(), env = process.env, apiKey, ttlMs = 6 * 3600_000 } = {}) {
  const key = apiKey === undefined ? coinalyzeKey(env) : apiKey, lists = new Map();
  let cooldownUntil = 0;
  async function get(path, params = {}) {
    if (!key) throw new Error('Coinalyze needs an API key: set COINALYZE_API_KEY or write it to secrets/coinalyze-api-key in the research home (free at coinalyze.net/account/api-key).');
    if (now() < cooldownUntil) throw new Error(`Coinalyze rate limit: wait ${Math.ceil((cooldownUntil - now()) / 1000)} s before the next read.`);
    const url = `${BASE}${path}${Object.keys(params).length ? `?${new URLSearchParams(params)}` : ''}`;
    const response = await fetchImpl(url, { headers: { accept: 'application/json', api_key: key }, signal: AbortSignal.timeout(15000) });
    if (response.status === 429) { const wait = Math.ceil(Number(response.headers?.get?.('retry-after'))) || 60; cooldownUntil = now() + wait * 1000; throw new Error(`Coinalyze rate limit (40 calls a minute): wait ${wait} s.`); }
    if (response.status === 401) throw new Error('Coinalyze rejected the API key (401). Check it at coinalyze.net/account/api-key.');
    if (!response.ok) throw new Error(`Coinalyze returned HTTP ${response.status} for ${path}`);
    return response.json();
  }
  async function list(path) {
    const hit = lists.get(path);
    if (hit && now() - hit.at < ttlMs) return hit.body;
    const body = await get(path);
    if (!Array.isArray(body)) throw new Error(`Coinalyze ${path} returned no list`);
    lists.set(path, { at: now(), body });
    return body;
  }
  /** The perpetual markets for a coin on the named venues (matched by name, e.g. binance,bybit) or on every venue, largest venues first. */
  async function perps(coin, venues) {
    const [exchanges, markets] = await Promise.all([list('/exchanges'), list('/future-markets')]), names = new Map(exchanges.map(e => [e.code, e.name])), norm = x => String(x).toLowerCase().replace(/[^a-z0-9]/g, '');
    let wanted = null;
    if (venues !== 'all') { wanted = []; for (const v of venues) { const codes = exchanges.filter(e => norm(e.name).includes(v)).map(e => e.code); if (!codes.length) throw new Error(`Coinalyze lists no exchange matching "${v}"`); wanted.push(...codes); } }
    return markets.filter(m => m.is_perpetual && String(m.base_asset).toUpperCase() === coin && (!wanted || wanted.includes(m.exchange))).map(m => ({ symbol: m.symbol, venue: names.get(m.exchange) ?? m.exchange, pair: m.symbol_on_exchange ?? null, margined: m.margined ?? null }))
      .sort((a, b) => rank(a.venue) - rank(b.venue) || String(a.venue).localeCompare(String(b.venue)) || quoteRank(a.pair) - quoteRank(b.pair));
  }
  /** Long and short liquidations in USD per interval for one coin's perpetuals, summed across the venues read. */
  async function liquidations({ coin = 'BTC', venue = 'all', interval = '1hour', hours } = {}) {
    const c = String(coin).trim().toUpperCase().replace(/[-_/]?(USDT?|USDC|PERP)$/, ''), named = String(venue).split(',').map(x => x.trim().toLowerCase().replace(/[^a-z0-9]/g, '')).filter(Boolean), v = !named.length || named.includes('all') ? 'all' : named.join(',');
    if (!COIN.test(c)) throw new Error('coin must be a ticker such as BTC, ETH or HYPE');
    const step = INTERVALS[interval];
    if (!step) throw new Error(`interval must be one of ${Object.keys(INTERVALS).join(', ')}`);
    const kept = interval === 'daily' ? Infinity : KEPT_INTRADAY * step / 3600, span = Math.min(Number.isFinite(hours) && hours > 0 ? hours : step * 48 / 3600, kept, 24 * 3650);
    const found = await perps(c, v === 'all' ? 'all' : named);
    if (!found.length) return { kind: 'liquidation_history', source: 'Coinalyze', coin: c, venue: v, interval, covered: false, observed_at: Math.floor(now() / 1000), note: `Coinalyze lists no ${c} perpetual${v === 'all' ? '' : ` on ${v}`}.` };
    const perVenue = v !== 'all' && named.length === 1 ? MAX_SYMBOLS : PER_VENUE, taken = new Map(), markets = found.filter(m => { const n = taken.get(m.venue) ?? 0; if (n >= perVenue) return false; taken.set(m.venue, n + 1); return true; }).slice(0, MAX_SYMBOLS), to = Math.floor(now() / 1000), from = to - Math.round(span * 3600);
    const body = await get('/liquidation-history', { symbols: markets.map(m => m.symbol).join(','), interval, from: String(from), to: String(to), convert_to_usd: 'true' });
    const bySymbol = new Map((Array.isArray(body) ? body : []).map(x => [x.symbol, Array.isArray(x.history) ? x.history : []])), total = new Map();
    const read = markets.filter(m => (bySymbol.get(m.symbol) ?? []).length), silent = markets.filter(m => !read.includes(m)).map(m => (m.pair ? `${m.venue} ${m.pair}` : m.venue));
    const unpublished = [...new Set(silent)];
    if (!read.length) return { kind: 'liquidation_history', source: 'Coinalyze', coin: c, venue: v, interval, covered: false, from, to, observed_at: to, no_data_venues: unpublished,
      note: `Coinalyze returned no liquidation bars for ${c} on ${unpublished.join(', ')} over this window. Coinalyze lists Hyperliquid markets but publishes no liquidations for them; for another venue it may mean none happened or the window is beyond what it keeps. This is no data, not zero liquidations.` };
    const venues = read.map(m => { const h = bySymbol.get(m.symbol); let long = 0, short = 0;
      for (const p of h) { if (!Number.isFinite(p.t)) continue; const l = Number.isFinite(p.l) ? p.l : 0, s = Number.isFinite(p.s) ? p.s : 0; long += l; short += s; const row = total.get(p.t) ?? { time: p.t, long_usd: 0, short_usd: 0 }; row.long_usd += l; row.short_usd += s; total.set(p.t, row); }
      return { venue: m.venue, pair: m.pair, long_usd: round(long), short_usd: round(short) }; });
    const rows = [...total.values()].sort((a, b) => a.time - b.time).map(r => ({ time: r.time, long_usd: round(r.long_usd), short_usd: round(r.short_usd) }));
    const long = rows.reduce((n, r) => n + r.long_usd, 0), short = rows.reduce((n, r) => n + r.short_usd, 0), peak = rows.reduce((p, r) => (r.long_usd + r.short_usd > (p ? p.long_usd + p.short_usd : -1) ? r : p), null);
    return { kind: 'liquidation_history', source: 'Coinalyze', coin: c, venue: v === 'all' ? 'all venues Coinalyze lists' : [...new Set(read.map(m => m.venue))].join(', '), interval, covered: true, from, to, observed_at: to,
      long_usd: round(long), short_usd: round(short), long_share_pct: long + short > 0 ? round(long / (long + short) * 100) : null, largest: peak && { time: peak.time, long_usd: peak.long_usd, short_usd: peak.short_usd },
      venues, rows, ...(unpublished.length ? { no_data_venues: unpublished } : {}), ...(found.length > markets.length ? { markets_left_out: found.length - markets.length } : {}),
      note: `Long and short liquidations in USD per ${interval} bar from Coinalyze, summed over ${read.length} perpetual market${read.length === 1 ? '' : 's'}${unpublished.length ? ` (no bars from ${unpublished.join(', ')}: no data, not zero)` : ''}; the bar still running is partial.${interval === 'daily' ? '' : ` Intraday bars reach back only about ${Math.round(kept)} hours at this interval; use daily for longer history.`} Data: Coinalyze (coinalyze.net).` };
  }
  return { liquidations, perps };
}

export function createTools({ fetchImpl = fetch, env = process.env } = {}) {
  const coinalyze = createCoinalyze({ fetchImpl, env });
  return [{ name: 'liquidation_history', description: 'Read perpetual-futures liquidations from Coinalyze: long and short liquidations in USD per bar (1min to daily) for one coin across the major venues (default) or named ones (binance, bybit, okx, bitget, ...), with totals, the long share, the largest bar and each venue. Intraday bars reach back about 1,500 bars; daily goes back years. Coinalyze publishes no Hyperliquid liquidations.',
    inputSchema: { type: 'object', properties: { coin: { type: 'string', maxLength: 16 }, venue: { type: 'string', maxLength: 30, description: 'all (default), or one or more venues: binance, bybit, okx, ...' }, interval: { type: 'string', enum: Object.keys(INTERVALS) }, hours: { type: 'number', minimum: 1, maximum: 87600 } }, additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: true }, handler: async args => coinalyze.liquidations(args) }];
}
