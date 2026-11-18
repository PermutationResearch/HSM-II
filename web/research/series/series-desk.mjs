// Series desk (2026-11-08): one way to read a price or rate series whatever its source, a local store of backfilled
// series in <home>/series.sqlite, quality checks and exports. Readers are passed in (no source imports):
//   crypto  Coinbase spot (or Binance with source:'binance')    perp    Hyperliquid perpetual candles
//   fx      ECB reference rates                                rate    FRED series (yields, fed funds, CPI)
//   equity  Yahoo chart bars
import { chmodSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { median } from './series-compute.mjs';
import { round } from '../core/lifecycle.mjs';

const CRYPTO = new Set(['BTC', 'ETH', 'SOL', 'XRP', 'DOGE', 'ADA', 'AVAX', 'LINK', 'LTC', 'BCH', 'DOT', 'SUI', 'HYPE', 'TRX', 'ATOM', 'NEAR', 'UNI', 'AAVE']);
const BUSINESS_DAYS = new Set(['fx', 'rate', 'equity']);
export const SERIES_KINDS = Object.freeze(['crypto', 'perp', 'fx', 'rate', 'equity']);

/** Which kind an asset name most likely is, when the caller did not say. */
export function guessKind(asset, fredIds = []) {
  const a = String(asset ?? '').trim().toUpperCase();
  if (/^[A-Z]{3}[/-]?[A-Z]{3}$/.test(a) && !CRYPTO.has(a.slice(0, 3))) return 'fx';
  if (CRYPTO.has(a) || /^[A-Z0-9]{2,10}-USD[CT]?$/.test(a)) return 'crypto';
  if (fredIds.includes(a)) return 'rate';
  return 'equity';
}

/** Gaps, order, value and freshness problems in a series, judged against its own typical step. */
export function qualityReport(rows, { kind = 'crypto', now = Date.now() } = {}) {
  const out = { rows: rows.length, first: rows[0]?.time ?? null, last: rows.at(-1)?.time ?? null, issues: [] };
  if (rows.length < 2) { out.issues.push({ type: 'too_short', detail: `${rows.length} row(s)` }); out.verdict = 'bad'; return out; }
  const diffs = rows.slice(1).map((r, i) => r.time - rows[i].time), step = median(diffs.filter(d => d > 0)) ?? 86400;
  out.step_seconds = step;
  const disorder = diffs.filter(d => d <= 0).length;
  if (disorder) out.issues.push({ type: 'unordered_or_duplicate', count: disorder });
  const minGap = BUSINESS_DAYS.has(kind) ? Math.max(2.5 * step, 4 * 86400) : 2.5 * step;
  const gaps = rows.slice(1).map((r, i) => ({ from: rows[i].time, to: r.time, missing_steps: Math.round((r.time - rows[i].time) / step) - 1 })).filter(g => g.to - g.from > minGap);
  if (gaps.length) out.issues.push({ type: 'gaps', count: gaps.length, largest: gaps.sort((a, b) => b.missing_steps - a.missing_steps).slice(0, 5) });
  const bad = rows.filter(r => !Number.isFinite(r.close) || (kind !== 'rate' && r.close <= 0));
  if (bad.length) out.issues.push({ type: 'invalid_values', count: bad.length, times: bad.slice(0, 5).map(r => r.time) });
  const ohlc = rows.filter(r => [r.open, r.high, r.low].every(Number.isFinite) && (r.high < Math.max(r.open, r.close) - 1e-9 || r.low > Math.min(r.open, r.close) + 1e-9));
  if (ohlc.length) out.issues.push({ type: 'ohlc_inconsistent', count: ohlc.length, times: ohlc.slice(0, 5).map(r => r.time) });
  if (kind !== 'rate') {
    const moves = rows.slice(1).map((r, i) => ({ time: r.time, move: Math.log(r.close / rows[i].close) })).filter(m => Number.isFinite(m.move));
    const mad = median(moves.map(m => Math.abs(m.move - median(moves.map(x => x.move)))));
    const jumps = mad ? moves.filter(m => Math.abs(m.move) > 10 * 1.4826 * mad && Math.abs(m.move) > 0.05) : [];
    if (jumps.length) out.issues.push({ type: 'outlier_moves', count: jumps.length, largest: jumps.sort((a, b) => Math.abs(b.move) - Math.abs(a.move)).slice(0, 5).map(j => ({ time: j.time, move_pct: round((Math.exp(j.move) - 1) * 100, 2) })) });
  }
  const age = Math.floor(now / 1000) - out.last, staleAfter = BUSINESS_DAYS.has(kind) ? Math.max(3 * step, 5 * 86400) : 3 * step;
  if (age > staleAfter) out.issues.push({ type: 'stale', age_seconds: age });
  out.verdict = out.issues.some(i => ['unordered_or_duplicate', 'invalid_values', 'too_short'].includes(i.type)) ? 'bad' : out.issues.length ? 'warnings' : 'ok';
  return out;
}

export function createSeriesDesk({ home, readers, jobs, fredIds = [], now = () => Date.now(), hedgeRead = null }) {
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'series.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS series (id TEXT PRIMARY KEY, kind TEXT NOT NULL, source TEXT NOT NULL, symbol TEXT NOT NULL, interval TEXT NOT NULL, name TEXT, provider TEXT, note TEXT,
      rows INTEGER NOT NULL DEFAULT 0, first_time INTEGER, last_time INTEGER, updated_at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS series_rows (series_id TEXT NOT NULL, time INTEGER NOT NULL, open REAL, high REAL, low REAL, close REAL NOT NULL, volume REAL, PRIMARY KEY (series_id, time)) WITHOUT ROWID;`);

  // Crypto spot comes from Coinbase. With the host's hedge (brief §14), Binance races it once Coinbase runs past its p95
  // and the first good answer wins; a Binance series says so, since it is quoted in USDT, not USD.
  const cryptoSeries = async (a, interval, days) => {
    const coinbase = () => readers.coinbase({ product: a, interval, days }).then(r => ({ r, src: 'coinbase' })), base = /^([A-Z0-9]{2,10})(?:-USD)?$/i.exec(a)?.[1];
    if (!hedgeRead || !base || !readers.binance) return coinbase();
    return (await hedgeRead('series:coinbase', coinbase, () => readers.binance({ symbol: base, interval, days }).then(r => ({ r: { ...r, note: `Coinbase had not answered in time, so this is Binance's ${base.toUpperCase()}USDT series, quoted in USDT, not USD.${r.note ? ` ${r.note}` : ''}` }, src: 'binance' })))).value;
  };
  // One live read, normalized: {kind, source, symbol, interval, rows:[{time, open, high, low, close, volume}]}.
  async function fetchSeries({ asset, kind, interval = '1d', days = 365, source }) {
    const k = kind || guessKind(asset, fredIds), a = String(asset ?? '').trim();
    if (!SERIES_KINDS.includes(k)) throw new Error(`kind must be one of ${SERIES_KINDS.join(', ')}`);
    if (!a) throw new Error('asset is required');
    let r, src;
    if (k === 'crypto' && source === 'binance') { r = await readers.binance({ symbol: a, interval, days }); src = 'binance'; }
    else if (k === 'crypto') ({ r, src } = await cryptoSeries(a, interval, days));
    else if (k === 'perp') { r = await readers.hyperliquid({ coin: a, interval, days }); src = 'hyperliquid'; }
    else if (k === 'fx') { r = await readers.ecb({ pair: a, days }); src = 'ecb'; }
    else if (k === 'rate') { r = await readers.fred({ id: a, days }); src = 'fred'; }
    else { r = await readers.yahoo({ symbol: a, interval, days }); src = 'yahoo'; }
    const rows = (r.rows || []).map(x => ({ time: x.time, open: x.open ?? null, high: x.high ?? null, low: x.low ?? null, close: x.close, volume: x.volume ?? null })).filter(x => Number.isFinite(x.time) && Number.isFinite(x.close));
    const symbol = r.symbol || r.coin || a.toUpperCase(), iv = ['fx', 'rate'].includes(k) ? '1d' : interval;
    return { kind: k, source: src, symbol, interval: iv, id: `${k}:${src}:${symbol}:${iv}`, name: r.name ?? null, provider: r.source, note: r.note, rows,
      observed_at:r.observed_at??null,source_as_of:r.source_as_of??r.last_time??null,currency:r.currency??null,cache:r.cache??null };
  }
  const summary = rows => { if (!rows.length) return null; const f = rows[0], l = rows.at(-1), hi = rows.reduce((a, r) => (r.close > a.close ? r : a)), lo = rows.reduce((a, r) => (r.close < a.close ? r : a));
    return { first: { time: f.time, close: f.close }, last: { time: l.time, close: l.close }, change_pct: f.close ? round((l.close / f.close - 1) * 100, 2) : null, high: { time: hi.time, close: hi.close }, low: { time: lo.time, close: lo.close }, points: rows.length }; };

  async function getSeries(args = {}) {
    const s = await fetchSeries(args), stored = db.prepare('SELECT rows, last_time FROM series WHERE id=?').get(s.id);
    return { kind: 'price_series', series_id: s.id, series_kind: s.kind, source: s.provider, venue: s.source, symbol: s.symbol, name: s.name, interval: s.interval, observed_at:s.observed_at,source_as_of:s.source_as_of,currency:s.currency,cache:s.cache,units:{prices:s.currency??'provider units; see source',volume:'provider units',time:'Unix seconds'}, rows: s.rows, summary: summary(s.rows),
      stored: stored ? { rows: stored.rows, last_time: stored.last_time } : null, note: s.note };
  }

  function store(s) {
    const insert = db.prepare('INSERT OR REPLACE INTO series_rows (series_id, time, open, high, low, close, volume) VALUES (?, ?, ?, ?, ?, ?, ?)');
    db.exec('BEGIN');
    try {
      for (const r of s.rows) insert.run(s.id, r.time, r.open, r.high, r.low, r.close, r.volume);
      const agg = db.prepare('SELECT COUNT(*) n, MIN(time) a, MAX(time) b FROM series_rows WHERE series_id=?').get(s.id);
      db.prepare(`INSERT INTO series (id, kind, source, symbol, interval, name, provider, note, rows, first_time, last_time, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET rows=excluded.rows, first_time=excluded.first_time, last_time=excluded.last_time, updated_at=excluded.updated_at, name=COALESCE(excluded.name, series.name), note=excluded.note`)
        .run(s.id, s.kind, s.source, s.symbol, s.interval, s.name, s.provider, s.note, agg.n, agg.a, agg.b, now());
      db.exec('COMMIT');
      return agg;
    } catch (e) { db.exec('ROLLBACK'); throw e; }
  }

  /** Start a backfill job: read up to `days` (only what is missing when the series is already stored) and store it. */
  function backfill(args = {}) {
    const days = Math.min(Math.max(Number(args.days) || 365, 1), 3650);
    const job = jobs.start('backfill', `Backfill ${args.asset} (${args.kind || guessKind(args.asset, fredIds)}, ${args.interval || '1d'}, ${days} days)`, async ({ signal, progress }) => {
      progress({ stage: 'reading' });
      const probeId = await fetchSeries({ ...args, days: 2 }).then(s => s.id).catch(() => null);
      const have = probeId && db.prepare('SELECT last_time, first_time FROM series WHERE id=?').get(probeId);
      const span = have && have.first_time <= Math.floor(now() / 1000) - days * 86400 ? Math.max(2, Math.ceil((now() / 1000 - have.last_time) / 86400) + 2) : days;
      const s = await fetchSeries({ ...args, days: span });
      signal.throwIfAborted();
      progress({ stage: 'storing', rows: s.rows.length });
      const agg = store(s);
      return { series_id: s.id, fetched_rows: s.rows.length, stored_rows: agg.n, first_time: agg.a, last_time: agg.b, incremental: span < days };
    });
    return { kind: 'job', job, note: 'The backfill runs in the background; series_status shows it and the stored series, job_status follows it.' };
  }

  function stored(id) {
    const meta = db.prepare('SELECT * FROM series WHERE id=?').get(id);
    if (!meta) throw new Error(`No stored series ${id}; backfill_series stores one, series_status lists them`);
    return { meta, rows: db.prepare('SELECT time, open, high, low, close, volume FROM series_rows WHERE series_id=? ORDER BY time').all(id) };
  }

  function status({ series_id } = {}) {
    const list = (series_id ? db.prepare('SELECT * FROM series WHERE id=?').all(series_id) : db.prepare('SELECT * FROM series ORDER BY updated_at DESC LIMIT 50').all())
      .map(s => ({ series_id: s.id, kind: s.kind, source: s.source, symbol: s.symbol, interval: s.interval, name: s.name, rows: s.rows, first_time: s.first_time, last_time: s.last_time, updated_at: Math.floor(s.updated_at / 1000), last_age_seconds: s.last_time ? Math.floor(now() / 1000) - s.last_time : null }));
    return { kind: 'series_status', observed_at: Math.floor(now() / 1000), series: list, jobs: jobs.list({ kind: 'backfill', limit: 10 }), home: path,
      note: 'Stored series live in the workspace home; a series is refreshed only when backfill_series runs again.' };
  }

  async function qualityCheck({ series_id, ...live } = {}) {
    const source = series_id ? stored(series_id) : null, s = source ? null : await fetchSeries(live);
    const rows = source ? source.rows : s.rows, kind = source ? source.meta.kind : s.kind;
    return { kind: 'quality_check', series_id: series_id ?? s.id, stored: !!source, observed_at: Math.floor(now() / 1000), ...qualityReport(rows, { kind, now: now() }),
      note: 'Judged against the series\' own median step; business-day series (FX, rates, equities) allow weekends and holidays. Outliers are moves beyond ten robust deviations and 5%; check them against the source before trusting or dropping them.' };
  }

  function exportData({ series_id, format = 'csv', from, to } = {}) {
    if (!['csv', 'json'].includes(format)) throw new Error('format must be csv or json (parquet needs a dependency this desk does not ship)');
    const { meta, rows: all } = stored(series_id), rows = all.filter(r => (!Number.isFinite(from) || r.time >= from) && (!Number.isFinite(to) || r.time <= to));
    const dir = join(home, 'exports');
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    const body = format === 'csv' ? ['time,date,open,high,low,close,volume', ...rows.map(r => [r.time, new Date(r.time * 1000).toISOString(), r.open ?? '', r.high ?? '', r.low ?? '', r.close, r.volume ?? ''].join(','))].join('\n') + '\n'
      : JSON.stringify({ series_id, kind: meta.kind, source: meta.provider, symbol: meta.symbol, interval: meta.interval, note: meta.note, rows }, null, 1);
    const file = join(dir, `${series_id.replace(/[^A-Za-z0-9.-]+/g, '_')}-${new Date(now()).toISOString().slice(0, 10)}.${format}`);
    writeFileSync(file, body, { mode: 0o600 });
    return { kind: 'export', series_id, format, path: file, rows: rows.length, bytes: Buffer.byteLength(body), sha256: createHash('sha256').update(body).digest('hex'), note: 'Written in the workspace home with owner-only permissions; the provider\'s terms still apply to the data.' };
  }

  const assetArgs = { asset: { type: 'string', maxLength: 32, description: 'BTC, BTC-USD, USD/JPY, DGS10, AAPL, xyz:GOLD' }, kind: { type: 'string', enum: SERIES_KINDS }, interval: { type: 'string', enum: ['1h', '4h', '1d', '1wk'] }, days: { type: 'integer', minimum: 1, maximum: 3650 }, source: { type: 'string', enum: ['coinbase', 'binance'] } };
  const tools = () => [
    { name: 'get_series', description: 'Read one price or rate series from its source: crypto spot (Coinbase, or Binance), Hyperliquid perps, FX (ECB reference rates), rates and macro (FRED: DGS10, DGS2, DFF, CPIAUCSL) or equities (Yahoo). Returns the rows and a summary (first, last, change, high, low). kind is guessed when omitted.', inputSchema: { type: 'object', properties: assetArgs, required: ['asset'], additionalProperties: false }, handler: getSeries },
    { name: 'backfill_series', description: 'Store a series in the workspace for later studies, exports and quality checks: starts a background job that reads up to `days` (only what is missing if stored already). Use when the person asks to keep, backfill or build up history.', inputSchema: { type: 'object', properties: assetArgs, required: ['asset'], additionalProperties: false }, handler: backfill },
    { name: 'series_status', description: 'List stored series (rows, first and last time, age) and recent backfill jobs.', inputSchema: { type: 'object', properties: { series_id: { type: 'string', maxLength: 120 } }, additionalProperties: false }, handler: status },
    { name: 'quality_check', description: 'Check a stored series (series_id) or a live one (asset, kind) for gaps, unordered or duplicate rows, invalid values, inconsistent OHLC, outlier moves and staleness, with a verdict: ok, warnings or bad.', inputSchema: { type: 'object', properties: { series_id: { type: 'string', maxLength: 120 }, ...assetArgs }, additionalProperties: false }, handler: qualityCheck },
    { name: 'export_data', description: 'Export a stored series as CSV or JSON into the workspace home exports folder; returns the path, row count and SHA-256.', inputSchema: { type: 'object', properties: { series_id: { type: 'string', maxLength: 120 }, format: { type: 'string', enum: ['csv', 'json'] }, from: { type: 'integer' }, to: { type: 'integer' } }, required: ['series_id'], additionalProperties: false }, handler: exportData },
  ];
  /** Rows for studies: a stored series by id, or a live read; with the series id either way. */
  async function load({ series_id, ...live } = {}) {
    if (series_id) { const { meta, rows } = stored(series_id); return { series_id, kind: meta.kind, symbol: meta.symbol, interval: meta.interval, source: meta.provider, stored: true, rows }; }
    const s = await fetchSeries({ days: 1825, ...live });
    return { series_id: s.id, kind: s.kind, symbol: s.symbol, interval: s.interval, source: s.provider, stored: false, rows: s.rows };
  }
  return { tools, getSeries, backfill, status, qualityCheck, exportData, load, db, close: () => db.close() };
}
