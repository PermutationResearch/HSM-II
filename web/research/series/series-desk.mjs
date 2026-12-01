// Series desk (2026-11-08): one way to read a price or rate series whatever its source, a local store of backfilled
// series in <home>/series.sqlite, quality checks and exports. Readers are passed in (no source imports):
//   crypto  Coinbase spot (or Binance with source:'binance')    perp    Hyperliquid perpetual candles
//   fx      ECB reference rates                                rate    FRED series (yields, fed funds, CPI)
//   equity  Yahoo chart bars
// A series named in the catalog (series/catalog.mjs) is read as the catalog says, before any guess. Every read is
// stamped (series/point-in-time.mjs): each row gets the time its value was first public, the series gets its units,
// publication rule, revision behaviour and a content hash, and a study is given only rows that were public by then.
import { chmodSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { median } from './series-compute.mjs';
import { round } from '../core/lifecycle.mjs';
import { catalogList, catalogSearch, describe, guessKind, lookup, pointInTime } from './catalog.mjs';
import { contentHash, periodEnd, stamp, usable } from './point-in-time.mjs';
import { ideaSearch } from './ideas.mjs';
import { createViews } from './register.mjs';

export { guessKind };
// The named series a model can ask for by asset, said once in get_series; FRED ids are named there already.
const NAMED = catalogList().filter(e => e.source !== 'fred' && !e.unavailable).map(e => `${e.asset} (${e.name.replace(/^Germany: /, 'German ').replace(/ \(.*$/, '')})`).join(', ');
const BUSINESS_DAYS = new Set(['fx', 'rate', 'equity']);
export const SERIES_KINDS = Object.freeze(['crypto', 'perp', 'fx', 'rate', 'equity']);
/** Days a late-published series may trail today before a read says so (catalog entries with `fresher`). */
const STALE_DAYS = 2;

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
    CREATE TABLE IF NOT EXISTS series_rows (series_id TEXT NOT NULL, time INTEGER NOT NULL, open REAL, high REAL, low REAL, close REAL NOT NULL, volume REAL, PRIMARY KEY (series_id, time)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS series_fetches (id INTEGER PRIMARY KEY, series_id TEXT NOT NULL, fetched_at INTEGER NOT NULL, content_hash TEXT NOT NULL, payload_hash TEXT, rows INTEGER NOT NULL, first_time INTEGER, last_time INTEGER);`);
  // Point-in-time columns (2026-11-18), added to stores made before them. A row's first_seen_at and first_close are
  // set the first time it is stored as a finished value and never change; a later different value counts in revisions.
  // An older release writing the same file replaces whole rows, which clears these for the rows it writes.
  const addColumn = (table, column, type) => { if (!db.prepare(`PRAGMA table_info(${table})`).all().some(c => c.name === column)) db.exec(`ALTER TABLE ${table} ADD COLUMN ${column} ${type}`); };
  for (const [column, type] of [['units', 'TEXT'], ['content_hash', 'TEXT'], ['fetched_at', 'INTEGER']]) addColumn('series', column, type);
  for (const [column, type] of [['first_seen_at', 'INTEGER'], ['first_close', 'REAL'], ['revisions', 'INTEGER NOT NULL DEFAULT 0'], ['fetch_id', 'INTEGER']]) addColumn('series_rows', column, type);
  const seconds = () => Math.floor(now() / 1000);
  // Every read of a series is recorded with its range (register.mjs): a window read before a spec is frozen is not a clean test of it.
  const views = createViews({ db, now });
  const timing = (meta, interval) => ({ publication: meta.publication, observation: meta.observation, frequency: meta.frequency, interval });
  /** What a result says about the data it used: where it is from, its units, when it was read, how it is published and revised, and a hash of the rows. */
  const dataOf = ({ id, provider, meta, rows, asOf, payloadHash = null, capturedFrom = null, held = 0 }) => ({ series_id: id, source: provider, units: meta.units, as_of: asOf, rows: rows.length, content_hash: contentHash(rows), ...(payloadHash ? { payload_hash: payloadHash } : {}),
    publication: meta.publication, revision: meta.revision, point_in_time: pointInTime(meta, { capturedFrom }), ...(meta.derived ? { derived: meta.derived } : {}), ...(held ? { not_yet_public: held } : {}) });

  // Crypto spot comes from Coinbase. With the host's hedge (brief §14), Binance races it once Coinbase runs past its p95
  // and the first good answer wins; a Binance series says so, since it is quoted in USDT, not USD.
  const cryptoSeries = async (a, interval, days) => {
    const coinbase = () => readers.coinbase({ product: a, interval, days }).then(r => ({ r, src: 'coinbase' })), base = /^([A-Z0-9]{2,10})(?:-USD)?$/i.exec(a)?.[1];
    if (!hedgeRead || !base || !readers.binance) return coinbase();
    return (await hedgeRead('series:coinbase', coinbase, () => readers.binance({ symbol: base, interval, days }).then(r => ({ r: { ...r, note: `Coinbase had not answered in time, so this is Binance's ${base.toUpperCase()}USDT series, quoted in USDT, not USD.${r.note ? ` ${r.note}` : ''}` }, src: 'binance' })))).value;
  };
  // One live read, normalized: {kind, source, symbol, interval, rows:[{time, open, high, low, close, volume}]}.
  async function fetchSeries({ asset, kind, interval = '1d', days = 365, source, patient = false }) {
    const a = String(asset ?? '').trim(), entry = lookup(a, kind), k = kind || guessKind(a, fredIds);
    if (!SERIES_KINDS.includes(k)) throw new Error(`kind must be one of ${SERIES_KINDS.join(', ')}`);
    if (!a) throw new Error('asset is required');
    let r, src;
    if (entry) {
      if (entry.unavailable) throw new Error(entry.unavailable);
      if (!readers[entry.source]) throw new Error(`${a} is read from ${entry.source}, which this desk was started without`);
      r = await entry.read(readers, { interval, days, patient }); src = entry.source;
    }
    else if (k === 'crypto' && source === 'binance') { r = await readers.binance({ symbol: a, interval, days }); src = 'binance'; }
    else if (k === 'crypto') ({ r, src } = await cryptoSeries(a, interval, days));
    else if (k === 'perp') { r = await readers.hyperliquid({ coin: a, interval, days }); src = 'hyperliquid'; }
    else if (k === 'fx') { r = await readers.ecb({ pair: a, days }); src = 'ecb'; }
    else if (k === 'rate') { r = await readers.fred({ id: a, days }); src = 'fred'; }
    else { r = await readers.yahoo({ symbol: a, interval, days }).catch(error => { throw new Error(`${error.message}. series_status lists the catalog of named series (rates, indexes, commodities, on-chain).`); }); src = 'yahoo'; }
    const rows = (r.rows || []).map(x => ({ time: x.time, open: x.open ?? null, high: x.high ?? null, low: x.low ?? null, close: x.close, volume: x.volume ?? null })).filter(x => Number.isFinite(x.time) && Number.isFinite(x.close));
    const symbol = r.symbol || r.coin || a.toUpperCase(), iv = ['fx', 'rate'].includes(k) ? '1d' : interval;
    return { kind: k, source: src, symbol, interval: iv, id: `${k}:${src}:${symbol}:${iv}`, name: r.name ?? entry?.name ?? null, provider: r.source ?? src, note: r.note ?? null, rows, stale: staleness(entry, rows),
      observed_at:r.observed_at??null,source_as_of:r.source_as_of??r.last_time??null,currency:r.currency??null,cache:r.cache??null,
      meta: describe({ source: src, symbol, currency: r.currency, unit: r.unit }), fetched_at: seconds(), payload_hash: r.payload_sha256 ?? null };
  }
  /** A catalog entry whose provider publishes late opts in with `fresher` (a current sibling's symbol, or null when there
   *  is none). When its newest row is more than STALE_DAYS old the read says how old, and which series to use for today's
   *  market (2026-11-21: Thalex's skew file ran 13 days behind and an answer leaned on it). */
  function staleness(entry, rows) {
    const last = rows.at(-1)?.time;
    if (!entry || !('fresher' in entry) || !Number.isFinite(last)) return null;
    const behind = Math.floor((now() / 1000 - last) / 86400);
    return behind > STALE_DAYS ? { days_behind: behind, last_day: new Date(last * 1000).toISOString().slice(0, 10), use_instead: entry.fresher } : null;
  }
  /** A live read's rows with their availability times, and what the read says about its data. */
  function stamped(s) {
    const rows = stamp(s.rows, { ...timing(s.meta, s.interval), seenAt: s.fetched_at }), ready = usable(rows, s.fetched_at);
    return { rows, ready, data: dataOf({ id: s.id, provider: s.provider, meta: s.meta, rows: ready, asOf: s.fetched_at, payloadHash: s.payload_hash, held: rows.length - ready.length }) };
  }
  const summary = rows => { if (!rows.length) return null; const f = rows[0], l = rows.at(-1), hi = rows.reduce((a, r) => (r.close > a.close ? r : a)), lo = rows.reduce((a, r) => (r.close < a.close ? r : a));
    return { first: { time: f.time, close: f.close }, last: { time: l.time, close: l.close }, change_pct: f.close ? round((l.close / f.close - 1) * 100, 2) : null, high: { time: hi.time, close: hi.close }, low: { time: lo.time, close: lo.close }, points: rows.length }; };

  async function getSeries(args = {}) {
    const s = await fetchSeries(args), stored = db.prepare('SELECT rows, last_time FROM series WHERE id=?').get(s.id), { rows, data } = stamped(s);
    views.record(s.id, rows);
    return { kind: 'price_series', series_id: s.id, series_kind: s.kind, source: s.provider, venue: s.source, symbol: s.symbol, name: s.name, interval: s.interval, observed_at:s.observed_at,source_as_of:s.source_as_of,currency:s.currency,cache:s.cache,units:{prices:s.meta.units,volume:'provider units',time:'Unix seconds'},
      rows: rows.map(({ ends_at: _ends, ...row }) => row), summary: summary(s.rows), data,
      stored: stored ? { rows: stored.rows, last_time: stored.last_time } : null, stale: s.stale,
      note: s.stale ? `${s.note ? `${s.note} ` : ''}The newest row is ${s.stale.last_day}, ${s.stale.days_behind} days ago${s.stale.use_instead ? `; for the current reading use ${s.stale.use_instead}` : '; no current series replaces it'}.` : s.note };
  }

  function store(s) {
    // A finished value (a published point, or a bar whose period has ended) is recorded as seen now, once. A bar still
    // forming is stored without that mark and replaced by the next read. A finished value that later differs keeps
    // its first value and time and adds to `revisions`.
    const insert = db.prepare(`INSERT INTO series_rows (series_id, time, open, high, low, close, volume, first_seen_at, first_close, revisions, fetch_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?)
      ON CONFLICT(series_id, time) DO UPDATE SET open=excluded.open, high=excluded.high, low=excluded.low, close=excluded.close, volume=excluded.volume, fetch_id=excluded.fetch_id,
        revisions = revisions + (first_seen_at IS NOT NULL AND close IS NOT excluded.close), first_close = COALESCE(first_close, excluded.first_close), first_seen_at = COALESCE(first_seen_at, excluded.first_seen_at)`);
    const at = s.fetched_at ?? seconds(), hash = contentHash(s.rows), meta = s.meta ?? describe({ source: s.source, symbol: s.symbol });
    db.exec('BEGIN');
    try {
      const fetch = Number(db.prepare('INSERT INTO series_fetches (series_id, fetched_at, content_hash, payload_hash, rows, first_time, last_time) VALUES (?, ?, ?, ?, ?, ?, ?)').run(s.id, at, hash, s.payload_hash ?? null, s.rows.length, s.rows[0]?.time ?? null, s.rows.at(-1)?.time ?? null).lastInsertRowid);
      for (const r of s.rows) {
        const finished = meta.observation === 'point' || periodEnd(r.time, { interval: s.interval, frequency: meta.frequency }) <= at;
        insert.run(s.id, r.time, r.open, r.high, r.low, r.close, r.volume, finished ? at : null, finished ? r.close : null, fetch);
      }
      const agg = db.prepare('SELECT COUNT(*) n, MIN(time) a, MAX(time) b FROM series_rows WHERE series_id=?').get(s.id);
      db.prepare(`INSERT INTO series (id, kind, source, symbol, interval, name, provider, note, rows, first_time, last_time, updated_at, units, content_hash, fetched_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET rows=excluded.rows, first_time=excluded.first_time, last_time=excluded.last_time, updated_at=excluded.updated_at, name=COALESCE(excluded.name, series.name), note=excluded.note, units=excluded.units, content_hash=excluded.content_hash, fetched_at=excluded.fetched_at`)
        .run(s.id, s.kind, s.source, s.symbol, s.interval, s.name, s.provider, s.note, agg.n, agg.a, agg.b, now(), meta.units, hash, at);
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
      const s = await fetchSeries({ ...args, days: span, patient: true });   // a backfill is prepared to wait for a series that costs a request a day
      signal.throwIfAborted();
      progress({ stage: 'storing', rows: s.rows.length });
      const agg = store(s);
      return { series_id: s.id, fetched_rows: s.rows.length, stored_rows: agg.n, first_time: agg.a, last_time: agg.b, incremental: span < days, content_hash: contentHash(s.rows), units: s.meta.units };
    });
    return { kind: 'job', job, note: 'The backfill runs in the background; series_status shows it and the stored series, job_status follows it.' };
  }

  function stored(id) {
    const meta = db.prepare('SELECT * FROM series WHERE id=?').get(id);
    if (!meta) throw new Error(`No stored series ${id}; backfill_series stores one, series_status lists them`);
    return { meta, rows: db.prepare('SELECT time, open, high, low, close, volume FROM series_rows WHERE series_id=? ORDER BY time').all(id) };
  }
  /** A stored series as a study may use it at `at`: availability times, first-published values where the provider revises, and only rows public by then. */
  function storedPointInTime(id, at) {
    const { meta } = stored(id), about = describe({ source: meta.source, symbol: meta.symbol, unit: meta.units }), vintage = about.revision.behavior === 'revised';
    const all = db.prepare('SELECT time, open, high, low, close, volume, first_seen_at, first_close, revisions, fetch_id FROM series_rows WHERE series_id=? ORDER BY time').all(id);
    const rows = stamp(all.map(r => ({ time: r.time, open: r.open, high: r.high, low: r.low, close: vintage && r.first_close !== null ? r.first_close : r.close, volume: r.volume, first_seen_at: r.first_seen_at, first_close: r.first_close, revisions: r.revisions, fetch_id: r.fetch_id })),
      { ...timing(about, meta.interval), seenAt: r => r.first_seen_at }), ready = usable(rows, at);
    const capturedFrom = all.reduce((min, r) => (r.first_seen_at !== null && (min === null || r.first_seen_at < min) ? r.first_seen_at : min), null);
    return { meta, about, rows, ready, data: dataOf({ id, provider: meta.provider, meta: about, rows: ready, asOf: meta.fetched_at ?? Math.floor(meta.updated_at / 1000), capturedFrom, held: rows.length - ready.length }) };
  }

  function status({ series_id } = {}) {
    const list = (series_id ? db.prepare('SELECT * FROM series WHERE id=?').all(series_id) : db.prepare('SELECT * FROM series ORDER BY updated_at DESC LIMIT 50').all())
      .map(s => ({ series_id: s.id, kind: s.kind, source: s.source, symbol: s.symbol, interval: s.interval, name: s.name, rows: s.rows, first_time: s.first_time, last_time: s.last_time, updated_at: Math.floor(s.updated_at / 1000), last_age_seconds: s.last_time ? Math.floor(now() / 1000) - s.last_time : null,
        units: s.units ?? null, content_hash: s.content_hash ?? null, revision: describe({ source: s.source, symbol: s.symbol }).revision.behavior }));
    return { kind: 'series_status', observed_at: Math.floor(now() / 1000), series: list, jobs: jobs.list({ kind: 'backfill', limit: 10 }), home: path, catalog: series_id ? undefined : catalogList(),
      note: 'Stored series live in the workspace home; a series is refreshed only when backfill_series runs again. catalog lists the named series get_series reads besides crypto, FX pairs, FRED ids and tickers.' };
  }

  async function qualityCheck({ series_id, ...live } = {}) {
    const source = series_id ? stored(series_id) : null, s = source ? null : await fetchSeries(live);
    const rows = source ? source.rows : s.rows, kind = source ? source.meta.kind : s.kind;
    return { kind: 'quality_check', series_id: series_id ?? s.id, stored: !!source, observed_at: Math.floor(now() / 1000), ...qualityReport(rows, { kind, now: now() }),
      note: 'Judged against the series\' own median step; business-day series (FX, rates, equities) allow weekends and holidays. Outliers are moves beyond ten robust deviations and 5%; check them against the source before trusting or dropping them.' };
  }

  function exportData({ series_id, format = 'csv', from, to } = {}) {
    if (!['csv', 'json'].includes(format)) throw new Error('format must be csv or json (parquet needs a dependency this desk does not ship)');
    // Every exported row carries what a later reader needs to trust it: the series, its source and units, when the
    // value was first public and first stored, how it is published and revised, and the hash of the read it came from.
    const { meta, about, rows: all, data } = storedPointInTime(series_id, Infinity), latest = new Map(stored(series_id).rows.map(r => [r.time, r.close]));
    const hashes = new Map(db.prepare('SELECT id, content_hash, fetched_at FROM series_fetches WHERE series_id=?').all(series_id).map(f => [f.id, f]));
    const rows = all.filter(r => (!Number.isFinite(from) || r.time >= from) && (!Number.isFinite(to) || r.time <= to)).map(r => ({ time: r.time, open: r.open, high: r.high, low: r.low, close: latest.get(r.time), volume: r.volume,
      first_close: r.first_close, available_at: r.available_at, first_seen_at: r.first_seen_at, as_of: hashes.get(r.fetch_id)?.fetched_at ?? null, revisions: r.revisions, content_hash: hashes.get(r.fetch_id)?.content_hash ?? null }));
    views.record(series_id, rows);
    const dir = join(home, 'exports'), quote = v => `"${String(v ?? '').replace(/"/g, '""')}"`, lag = about.publication.rule === 'period_end' ? `period_end+${about.publication.lag_seconds}s` : about.publication.rule;
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    const body = format === 'csv' ? ['time,date,open,high,low,close,volume,series_id,source,units,as_of,available_at,first_seen_at,first_close,revisions,publication,revision,content_hash',
      ...rows.map(r => [r.time, new Date(r.time * 1000).toISOString(), r.open ?? '', r.high ?? '', r.low ?? '', r.close, r.volume ?? '', quote(series_id), quote(meta.provider), quote(about.units), r.as_of ?? '', r.available_at, r.first_seen_at ?? '', r.first_close ?? '', r.revisions, lag, about.revision.behavior, r.content_hash ?? ''].join(','))].join('\n') + '\n'
      : JSON.stringify({ series_id, kind: meta.kind, source: meta.provider, symbol: meta.symbol, interval: meta.interval, note: meta.note, data, rows }, null, 1);
    const file = join(dir, `${series_id.replace(/[^A-Za-z0-9.-]+/g, '_')}-${new Date(now()).toISOString().slice(0, 10)}.${format}`);
    writeFileSync(file, body, { mode: 0o600 });
    return { kind: 'export', series_id, format, path: file, rows: rows.length, bytes: Buffer.byteLength(body), sha256: createHash('sha256').update(body).digest('hex'), note: 'Written in the workspace home with owner-only permissions; the provider\'s terms still apply to the data.' };
  }

  const assetArgs = { asset: { type: 'string', maxLength: 32, description: 'BTC, BTC-USD, USD/JPY, DGS10, AAPL, xyz:GOLD, or a named series such as DE10Y' }, kind: { type: 'string', enum: SERIES_KINDS }, interval: { type: 'string', enum: ['1h', '4h', '1d', '1wk'] }, days: { type: 'integer', minimum: 1, maximum: 3650 }, source: { type: 'string', enum: ['coinbase', 'binance'] } };
  const tools = () => [
    { name: 'get_series', description: `Read one price or rate series from its source: crypto spot (Coinbase, or Binance), Hyperliquid perps, FX (ECB reference rates), rates and macro (FRED: DGS10, DGS2, DFF, CPIAUCSL) or equities (Yahoo). Named series are read by asset: ${NAMED}. Returns the rows, each with the time its value was first public, a summary (first, last, change, high, low) and what the data is (units, publication, revisions). kind is guessed when omitted.`, inputSchema: { type: 'object', properties: assetArgs, required: ['asset'], additionalProperties: false }, handler: getSeries },
    { name: 'backfill_series', description: 'Store a series in the workspace for later studies, exports and quality checks: starts a background job that reads up to `days` (only what is missing if stored already). Use when the person asks to keep, backfill or build up history.', inputSchema: { type: 'object', properties: assetArgs, required: ['asset'], additionalProperties: false }, handler: backfill },
    { name: 'series_status', description: 'List stored series (rows, first and last time, age) and recent backfill jobs.', inputSchema: { type: 'object', properties: { series_id: { type: 'string', maxLength: 120 } }, additionalProperties: false }, handler: status },
    { name: 'quality_check', description: 'Check a stored series (series_id) or a live one (asset, kind) for gaps, unordered or duplicate rows, invalid values, inconsistent OHLC, outlier moves and staleness, with a verdict: ok, warnings or bad.', inputSchema: { type: 'object', properties: { series_id: { type: 'string', maxLength: 120 }, ...assetArgs }, additionalProperties: false }, handler: qualityCheck },
    { name: 'export_data', description: 'Export a stored series as CSV or JSON into the workspace home exports folder; returns the path, row count and SHA-256.', inputSchema: { type: 'object', properties: { series_id: { type: 'string', maxLength: 120 }, format: { type: 'string', enum: ['csv', 'json'] }, from: { type: 'integer' }, to: { type: 'integer' } }, required: ['series_id'], additionalProperties: false }, handler: exportData },
  ];
  /** Rows for studies: a stored series by id, or a live read, holding only values that were public by now, each with the time it became so. */
  async function load({ series_id, ...live } = {}) {
    // A series that costs about a request a day to rebuild is studied from its stored copy, topped up with the days
    // since it was stored. A top-up that fails leaves the stored copy in use: its last day and read time say how old it is.
    const slow = series_id ? null : lookup(live.asset, live.kind);
    if (slow?.stored_history) {
      const id = `${slow.kind}:${slow.source}:${slow.symbol}:1d`, have = db.prepare('SELECT last_time FROM series WHERE id=?').get(id);
      if (!have) throw new Error(`${slow.symbol} has no stored history yet. It is rebuilt at about one request a day, so store it once with backfill_series (asset ${slow.symbol}, days up to 3650; it runs in the background), then studies read the stored copy.`);
      const gap = Math.floor(seconds() / 86400) - Math.floor(have.last_time / 86400) - 1;   // complete UTC days since the last stored one
      if (gap > 0) await fetchSeries({ ...live, days: Math.min(gap + 2, 90), patient: true }).then(store).catch(() => {});
      series_id = id;
    }
    if (series_id) { const { meta, ready, data } = storedPointInTime(series_id, seconds()); views.record(series_id, ready); return { series_id, kind: meta.kind, symbol: meta.symbol, interval: meta.interval, source: meta.provider, stored: true, rows: ready, data }; }
    const s = await fetchSeries({ days: 1825, ...live }), { ready, data } = stamped(s);
    views.record(s.id, ready);
    return { series_id: s.id, kind: s.kind, symbol: s.symbol, interval: s.interval, source: s.provider, stored: false, rows: ready, data };
  }
  // The launcher's series entries: the named catalog, then the strategy ideas a backtest can start from.
  return { tools, getSeries, backfill, status, qualityCheck, exportData, load, catalogSearch: () => [...catalogSearch(), ...ideaSearch()], db, close: () => db.close() };
}
