// Personal-use LSE Data 3.0 history. Contract: londonstrategicedge/lse-data, docs/api.md (2026-11-17).
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const BASE = 'https://download.londonstrategicedge.com';
const MARKETS = ['us_stocks', 'uk_stocks', 'ca_stocks', 'forex', 'crypto', 'futures', 'indices', 'commodities'];
const MACRO = ['observation', 'yield'], TIMEFRAMES = ['1d', '1w', '1mo'];
const NOTE = 'Personal research only; company use and distribution require a separate LSE licence. LSE produces its own market prices, not guaranteed official exchange prints; inputs are not disclosed. Historical data may be revised. Not executable quotes or point-in-time vintages. Retrieval time is not publication time. Data: London Strategic Edge.';
const number = v => (typeof v === 'number' || (typeof v === 'string' && v.trim() && v !== '\\N')) && Number.isFinite(Number(v)) ? Number(v) : null;
const text = v => typeof v === 'string' && v.trim() ? v : null;
const schema = (properties, required = []) => ({ type: 'object', properties, required, additionalProperties: false });
function choice(v, allowed, name) { if (!allowed.includes(v)) throw Error(`${name} must be one of ${allowed.join(', ')}`); }
function integer(v, min, max, name) { if (!Number.isSafeInteger(v) || v < min || v > max) throw Error(`${name} must be an integer from ${min} to ${max}`); }
function code(v, name) { if (typeof v !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$/.test(v)) throw Error(`${name} must be a code from the LSE catalogue`); }
function day(v, name) {
  if (typeof v !== 'string' || !/^\d{4}-\d{2}-\d{2}$/.test(v) || !Number.isFinite(Date.parse(v)) || new Date(v).toISOString().slice(0, 10) !== v) throw Error(`${name} must be a real YYYY-MM-DD date`);
  return v;
}
function windowOf(from, to, maxDays) {
  day(from, 'from'); day(to, 'to');
  const days = (Date.parse(to) - Date.parse(from)) / 86400000;
  if (days < 0 || days > maxDays) throw Error(`from must be on or before to, at most ${maxDays} days apart`);
}
function timestamp(v) {
  if (typeof v !== 'string' || !/^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d+)?Z?$/.test(v)) throw Error('LSE row has no valid UTC timestamp');
  day(v.slice(0, 10), 'candle timestamp');
  const at = Date.parse(v.replace(' ', 'T').replace(/Z?$/, 'Z'));
  if (!Number.isFinite(at)) throw Error('LSE row has no valid UTC timestamp');
  return at / 1000;
}
function ordered(rows, key) { if (rows.some((r, i) => i && r[key] <= rows[i - 1][key])) throw Error('LSE history is unordered or has duplicate observations'); return rows; }
function csv(raw) {
  // Candle fields are timestamps, dates and numbers, so none can contain a comma or newline.
  const lines = raw.trim().split(/\r?\n/), cells = line => line.split(',').map(s => s.startsWith('"') && s.endsWith('"') ? s.slice(1, -1).replaceAll('""', '"') : s);
  const columns = cells(lines.shift() ?? '');
  if (new Set(columns).size !== columns.length || !['time', 'open', 'high', 'low', 'close', 'volume', 'date'].every(k => columns.includes(k))) throw Error('LSE candle CSV columns changed');
  return lines.map(line => { const values = cells(line); if (values.length !== columns.length) throw Error('LSE candle CSV row is malformed'); return Object.fromEntries(columns.map((k, i) => [k, values[i]])); });
}
function page(data, field, limit, offset) {
  if (!Array.isArray(data?.[field]) || data[field].length > limit || data.count !== data[field].length || data.limit !== limit || data.offset !== offset || !Number.isSafeInteger(data.total) || data.total < 0 || (data.count && data.total < offset + data.count) || (!data.count && offset < data.total)) throw Error('LSE catalogue pagination changed');
  return { rows: data[field], total: data.total, limit, offset, next_offset: offset + data.count < data.total ? offset + data.count : null, partial: offset > 0 || offset + data.count < data.total };
}
function macroIdentity(r) {
  if (!r || typeof r.code !== 'string' || !text(r.name)) throw Error('LSE macro series identity is missing');
  return { code: r.code, name: r.name, country: text(r.country), category: text(r.category), unit: text(r.unit), frequency: text(r.frequency), frequency_source: text(r.frequency_source), frequency_note: text(r.frequency_note), first: text(r.first), last: text(r.last), stored_records: number(r.stored_records), latest_value: number(r.latest_value), latest_at: text(r.latest_at) };
}

export function createLse({ fetchImpl = fetch, now = () => Date.now(), apiKey, env = process.env, home } = {}) {
  function key() {
    let value = apiKey ?? env.LSE_API_KEY;
    if (value === undefined) {
      const path = env.LSE_API_KEY_FILE || join(home || env.RESEARCH_HOME || env.MARKET_DESK_HOME || join(homedir(), '.market-desk'), 'credentials', 'lse-api-key');
      try { value = readFileSync(path, 'utf8'); } catch (e) { if (e.code !== 'ENOENT') throw Error('Cannot read the local LSE API key file'); }
    }
    if (typeof value !== 'string' || !value.trim() || /\s/.test(value.trim())) throw Error('LSE is not configured: set LSE_API_KEY or save your personal key in <research-home>/credentials/lse-api-key (owner-only permissions)');
    return value.trim();
  }
  async function read(path, query, format = 'json') {
    const secret = key(), url = new URL(path, BASE);
    for (const [k, v] of Object.entries(query)) if (v !== undefined) url.searchParams.set(k, String(v));
    let response;
    try { response = await fetchImpl(url, { headers: { accept: format === 'csv' ? 'text/csv' : 'application/json', 'X-API-Key': secret }, redirect: 'error', signal: AbortSignal.timeout(20000) }); }
    catch { throw Error('LSE request failed before a response; no history was accepted'); }
    const chunks = []; let size = 0;
    for await (const chunk of response.body ?? []) { size += chunk.length; if (size > 4 * 1024 * 1024) throw Error('LSE response exceeded 4 MiB; narrow the date window'); chunks.push(chunk); }
    const bytes = Buffer.concat(chunks), hash = createHash('sha256').update(bytes).digest('hex');
    if (!response.ok) {
      let reason; try { reason = JSON.parse(bytes.toString('utf8')).code; } catch { /* Keep the HTTP error. */ }
      const safeCode = typeof reason === 'string' && /^[a-z][a-z0-9-]{0,60}$/.test(reason) && !reason.includes(secret) ? ` (${reason})` : '';
      const retry = /^\d{1,7}$/.test(response.headers.get('retry-after') ?? '') ? `; retry after ${response.headers.get('retry-after')} seconds` : '';
      throw Error(`LSE returned HTTP ${response.status}${safeCode}${retry}`);
    }
    if (format === 'csv') {
      if (response.headers.get('x-checksum-sha256') !== hash) throw Error('LSE export checksum is missing or does not match; no history accepted');
      const length = response.headers.get('content-length');
      if (length !== null && (!/^\d+$/.test(length) || Number(length) !== size)) throw Error('LSE export length does not match; no history accepted');
    }
    const fetched_at = new Date(now()).toISOString();
    const meta = { source: 'London Strategic Edge', source_url: url.href, fetched_at, observed_at: Math.floor(Date.parse(fetched_at) / 1000), source_as_of: null, source_sha256: hash, note: NOTE };
    let data;
    try { data = format === 'csv' ? csv(bytes.toString('utf8')) : JSON.parse(bytes.toString('utf8')); }
    catch (e) { if (format === 'csv') throw e; throw Error('LSE returned invalid JSON; no result accepted'); }
    return { data, meta, headers: response.headers };
  }
  function searchArgs(query, limit, offset) { if (typeof query !== 'string' || query.length > 128) throw Error('query must be at most 128 characters'); integer(limit, 1, 50, 'limit'); integer(offset, 0, 1000000, 'offset'); }
  async function instruments({ market = 'us_stocks', query = '', limit = 10, offset = 0 } = {}) {
    choice(market, MARKETS, 'market'); searchArgs(query, limit, offset);
    const { data, meta } = await read('/v3/pairs', { market, q: query, limit, offset });
    if (data.market !== market) throw Error('LSE returned another market');
    const result = page(data, 'pairs', limit, offset);
    const rows = result.rows.map(r => { if (r.folder !== market || !text(r.symbol) || !text(r.name)) throw Error('LSE instrument identity is missing or belongs to another market'); return { market: r.folder, symbol: r.symbol, name: r.name, active: typeof r.active === 'boolean' ? r.active : null, listed_date: text(r.listed_date), delisted_date: text(r.delisted_date), availability: r.availability ?? null }; });
    return { kind: 'lse_instruments', ...meta, ...result, rows, market, query, coverage: 'One catalogue page; use the exact market and symbol for history. BTCUSDT is quoted in USDT, not USD.' };
  }
  async function priceHistory({ market, symbol, from, to, timeframe = '1d', adjusted = true, limit = 5000 } = {}) {
    choice(market, MARKETS, 'market'); code(symbol, 'symbol'); choice(timeframe, TIMEFRAMES, 'timeframe'); windowOf(from, to, 3660); integer(limit, 1, 5000, 'limit');
    if (typeof adjusted !== 'boolean') throw Error('adjusted must be boolean');
    const { data, meta, headers } = await read('/v3/export', { market, symbol, timeframe, from, to, adjusted: adjusted ? 1 : 0, data: 'candles', format: 'csv' }, 'csv');
    if (!/^\d+$/.test(headers.get('x-export-rows') ?? '') || Number(headers.get('x-export-rows')) !== data.length || headers.get('x-lse3-adjusted') !== (adjusted ? '1' : '0')) throw Error('LSE export row count or adjustment flag does not match');
    if (!data.length || data.length > 10000) throw Error('LSE export has no rows or exceeds 10000 candles; narrow the window');
    const all = ordered(data.map(r => ({ time: timestamp(r.time), session_date: day(r.date, 'candle session date'), open: number(r.open), high: number(r.high), low: number(r.low), close: number(r.close), volume: number(r.volume), trades: number(r.trades) })), 'time');
    const rows = all.slice(0, limit);
    return { kind: 'lse_price_history', ...meta, market, symbol, timeframe, adjusted, currency: null, units: { prices: 'provider quote units; currency not supplied by this endpoint', volume: 'provider units', time: 'Unix seconds UTC' }, rows, returned: rows.length, rows_in_window: all.length, partial: rows.length < all.length,
      coverage: { from, to, date_bounds: 'exchange session dates, both inclusive', first_session: all[0].session_date, last_session: all.at(-1).session_date, next_from: all[limit]?.session_date ?? null }, checksum_verified: true, export_id: text(headers.get('x-export-id')) };
  }
  async function macroSearch({ kind = 'observation', query = '', country, limit = 10, offset = 0 } = {}) {
    choice(kind, MACRO, 'kind'); searchArgs(query, limit, offset);
    if (country !== undefined && (typeof country !== 'string' || !/^[A-Z]{2}$/.test(country))) throw Error('country must be two uppercase letters');
    const { data, meta } = await read('/v3/macro', { kind, country, q: query, limit, offset });
    if (data.kind !== kind) throw Error('LSE returned another macro kind');
    const result = page(data, 'series', limit, offset);
    return { kind: 'lse_macro_catalogue', ...meta, ...result, rows: result.rows.map(macroIdentity), macro_kind: kind, country: country ?? null, query, coverage: 'One catalogue page. Frequency may be inferred; latest_at is an observation date, not a guaranteed publication timestamp.' };
  }
  async function macroSeries({ kind = 'observation', code: seriesCode, from, to, limit = 5000 } = {}) {
    choice(kind, MACRO, 'kind'); code(seriesCode, 'code'); windowOf(from, to, 36525); integer(limit, 1, 5000, 'limit');
    const catalogue = await read('/v3/macro', { kind, code: seriesCode, limit: 1, offset: 0 });
    if (catalogue.data.kind !== kind || !Array.isArray(catalogue.data.series) || catalogue.data.series.length !== 1 || catalogue.data.series[0].code !== seriesCode) throw Error('LSE has no exact macro series match; search the macro catalogue first');
    const identity = macroIdentity(catalogue.data.series[0]);
    const { data, meta } = await read('/v3/macro/series', { kind, code: seriesCode, from, to });
    const field = kind === 'yield' ? 'close' : 'value';
    if (data.kind !== kind || data.code !== seriesCode || !Array.isArray(data.rows) || data.rows.length > 40000 || !Array.isArray(data.columns) || !['day', field].every(k => data.columns.includes(k))) throw Error('LSE macro history contract changed or returned another series');
    const all = ordered(data.rows.map(r => { const date = day(r.day, 'observation date'); if (date < from || date > to) throw Error('LSE returned an observation outside the requested dates'); return { date, time: Date.parse(date) / 1000, value: number(r[field]) }; }), 'time');
    const rows = all.slice(0, limit);
    return { kind: 'lse_macro_history', ...meta, macro_kind: kind, series: identity, rows, returned: rows.length, rows_in_window: all.length, partial: rows.length < all.length,
      catalogue_provenance: catalogue.meta, coverage: { from, to, next_from: all[limit]?.date ?? null, time_basis: 'observation period, not release/publication time; revised history, not a historical vintage' } };
  }
  return { instruments, priceHistory, macroSearch, macroSeries };
}

export function createTools(context = {}) {
  const r = createLse(context), annotations = { readOnlyHint: true, destructiveHint: false, openWorldHint: true };
  const market = { type: 'string', enum: MARKETS }, query = { type: 'string', maxLength: 128 }, offset = { type: 'integer', minimum: 0, maximum: 1000000 }, pageLimit = { type: 'integer', minimum: 1, maximum: 50 };
  const date = { type: 'string', pattern: '^\\d{4}-\\d{2}-\\d{2}$' }, limit = { type: 'integer', minimum: 1, maximum: 5000 }, kind = { type: 'string', enum: MACRO };
  return [
    { name: 'search_lse_instruments', description: 'Search London Strategic Edge historical-price instruments by name or symbol in a market: US, UK or Canadian stocks, FX, crypto, futures, indices or commodities. Returns one catalogue page with exact symbols and availability for get_lse_price_history. Personal LSE API key required; BTCUSDT is USDT, not USD.', inputSchema: schema({ market, query, limit: pageLimit, offset }), annotations, handler: a => r.instruments(a) },
    { name: 'get_lse_price_history', description: 'Read London Strategic Edge historical daily, weekly or monthly price candles for an exact market and symbol between inclusive session dates, at most ten years per request. Returns OHLCV, session dates, split-adjustment status and verified export checksum. LSE prices are proprietary derived prices, not guaranteed exchange prints; history can be revised. Personal API key required. Not live quotes or a total-return series.', inputSchema: schema({ market, symbol: { type: 'string', maxLength: 128 }, from: date, to: date, timeframe: { type: 'string', enum: TIMEFRAMES }, adjusted: { type: 'boolean' }, limit }, ['market', 'symbol', 'from', 'to']), annotations, handler: a => r.priceHistory(a) },
    { name: 'search_lse_macro_series', description: 'Search London Strategic Edge macroeconomic observations or government bond yields by topic and optional country. Returns a page of series codes, units, frequency, dates and record counts for get_lse_macro_series. For inflation, employment, GDP, policy rates or yields across countries. Personal API key required. Not an upcoming-release calendar.', inputSchema: schema({ kind, query, country: { type: 'string', pattern: '^[A-Z]{2}$' }, limit: pageLimit, offset }), annotations, handler: a => r.macroSearch(a) },
    { name: 'get_lse_macro_series', description: 'Read London Strategic Edge macro observation or bond-yield history by exact catalogue code and inclusive YYYY-MM-DD dates, with provider units and frequency. Search search_lse_macro_series first when the code is unknown. Negative values, zero and missing measurements stay distinct. Dates are observation periods, not publication times; revised history is not point-in-time backtest evidence. Personal API key required.', inputSchema: schema({ kind, code: { type: 'string', maxLength: 128 }, from: date, to: date, limit }, ['code', 'from', 'to']), annotations, handler: a => r.macroSeries(a) },
  ];
}
