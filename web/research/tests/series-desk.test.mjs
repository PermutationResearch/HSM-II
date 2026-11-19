// The series desk: sources normalized to one row shape, a stored series in the workspace home built by a background
// job (incremental on the second run), quality verdicts and exports. Source readers are faked at their HTTP seam.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSeriesDesk, guessKind, qualityReport } from '../series/series-desk.mjs';
import { createJobRunner } from '../core/job-runner.mjs';
import { createCoinbase } from '../sources/coinbase/coinbase.mjs';
import { createFred } from '../sources/fred/fred.mjs';
import { createFrankfurter, fxPair } from '../sources/frankfurter/frankfurter.mjs';
import { createYahooChart } from '../sources/yahoo-chart/yahoo-chart.mjs';
import { createBinance } from '../sources/binance/binance.mjs';
import { createSourceCalls } from '../latency/source-calls.mjs';

const NOW = Date.UTC(2026, 10, 8, 12), DAY = 86400;
const ok = body => ({ ok: true, status: 200, json: async () => body, text: async () => (typeof body === 'string' ? body : JSON.stringify(body)) });

test('kind is guessed from the asset name', () => {
  assert.equal(guessKind('USD/JPY'), 'fx');
  assert.equal(guessKind('EURUSD'), 'fx');
  assert.equal(guessKind('BTC'), 'crypto');
  assert.equal(guessKind('ETH-USD'), 'crypto');
  assert.equal(guessKind('DGS10', ['DGS10']), 'rate');
  assert.equal(guessKind('AAPL'), 'equity');
  assert.deepEqual(fxPair('jpy'), ['USD', 'JPY']);
});

test('Coinbase candles page backwards in 300s and come back oldest first without duplicates', async () => {
  const calls = [];
  const fetchImpl = async url => {
    calls.push(url);
    const u = new URL(url), start = Date.parse(u.searchParams.get('start')) / 1000, end = Date.parse(u.searchParams.get('end')) / 1000, out = [];
    for (let t = Math.floor(end / DAY) * DAY; t >= start; t -= DAY) out.push([t, 1, 3, 2, 2.5, 10]);
    return ok(out);
  };
  const r = await createCoinbase({ fetchImpl, now: () => NOW }).candles({ product: 'btc', days: 400 });
  assert.equal(calls.length, 2, '400 daily candles need two pages');
  assert.equal(r.symbol, 'BTC-USD');
  assert.ok(r.rows.every((x, i) => i === 0 || x.time > r.rows[i - 1].time), 'strictly ascending');
  assert.deepEqual(r.rows[0], { time: r.rows[0].time, open: 2, high: 3, low: 1, close: 2.5, volume: 10 }, 'Coinbase order is time, low, high, open, close, volume');
});

test('FRED CSV skips missing values; ECB rates and Yahoo bars are read into the same row shape', async () => {
  const fred = createFred({ fetchImpl: async () => ok('observation_date,DGS10\n2026-11-04,4.10\n2026-11-05,\n2026-11-06,4.20\n'), now: () => NOW });
  assert.deepEqual((await fred.series({ id: 'dgs10' })).rows.map(r => r.close), [4.1, 4.2]);
  await assert.rejects(createFred({ fetchImpl: async () => ok('<html>no</html>'), now: () => NOW }).series({ id: 'NOPE' }), /no series NOPE/);
  const ecb = createFrankfurter({ fetchImpl: async () => ok({ rates: { '2026-11-06': { JPY: 158.2 }, '2026-11-05': { JPY: 157.9 } } }), now: () => NOW });
  assert.deepEqual((await ecb.rates({ pair: 'USD/JPY' })).rows.map(r => r.close), [157.9, 158.2]);
  const yahoo = createYahooChart({ fetchImpl: async () => ok({ chart: { result: [{ meta: { currency: 'USD', longName: 'Apple Inc.' }, timestamp: [1, 2, 3], indicators: { quote: [{ open: [1, 2, 3], high: [1, 2, 3], low: [1, 2, 3], close: [1, null, 3], volume: [5, 5, 5] }] } }] } }), now: () => NOW });
  const y = await yahoo.chart({ symbol: 'aapl' });
  assert.deepEqual(y.rows.map(r => r.close), [1, 3], 'a bar without a close is dropped');
  assert.equal(y.name, 'Apple Inc.');
  await assert.rejects(createBinance({ fetchImpl: async () => ({ ok: false, status: 451 }), now: () => NOW }).klines({ symbol: 'BTC' }), /refuses requests from this region/);
});

test('quality report: weekends are not gaps for business-day series, but a week missing is; outliers and stale data are flagged', () => {
  const days = [0, 1, 2, 3, 4, 7, 8, 9, 10, 11, 14, 22, 23].map(d => ({ time: 1_790_000_000 + d * DAY, open: 100, high: 103, low: 99, close: 100 + (d % 3) }));
  const fx = qualityReport(days, { kind: 'fx', now: (1_790_000_000 + 24 * DAY) * 1000 });
  assert.deepEqual(fx.issues.map(i => i.type), ['gaps'], 'only the eight-day hole');
  assert.equal(fx.issues[0].count, 1);
  assert.equal(fx.verdict, 'warnings');
  const crypto = qualityReport(days, { kind: 'crypto', now: (1_790_000_000 + 24 * DAY) * 1000 });
  assert.equal(crypto.issues.find(i => i.type === 'gaps').count, 3, 'a 24/7 series counts weekends as gaps');
  const jump = Array.from({ length: 40 }, (_, i) => ({ time: i * DAY, close: i === 20 ? 300 : 100 + (i % 2) }));
  const j = qualityReport(jump, { kind: 'crypto', now: 100 * DAY * 1000 });
  assert.equal(j.issues.find(i => i.type === 'outlier_moves').count, 2, 'the spike up and back down');
  assert.ok(j.issues.some(i => i.type === 'stale'));
  assert.equal(qualityReport([{ time: 2, close: 1 }, { time: 1, close: 1 }, { time: 3, close: -1 }], { kind: 'crypto' }).verdict, 'bad');
});

test('backfill stores a series in the home through a job, the second run reads only what is missing, and export writes an owner-only file', async t => {
  const home = mkdtempSync(join(tmpdir(), 'series-desk-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  let clock = NOW;
  const asked = [];
  const coinbase = async ({ days }) => { asked.push(days); const end = Math.floor(clock / 1000 / DAY) * DAY; return { symbol: 'BTC-USD', source: 'Coinbase', note: 'n', rows: Array.from({ length: Math.min(days, 400) }, (_, i) => ({ time: end - i * DAY, open: 1, high: 2, low: 1, close: 1.5, volume: 1 })).reverse() }; };
  const jobs = createJobRunner({ home, now: () => clock });
  const desk = createSeriesDesk({ home, jobs, now: () => clock, readers: { coinbase } });
  t.after(() => { desk.close(); jobs.close(); });
  const first = desk.backfill({ asset: 'BTC', days: 100 });
  const done = await jobs.settled(first.job.id);
  assert.equal(done.status, 'done', done.error);
  assert.equal(done.result.stored_rows, 100);
  assert.equal(done.result.incremental, false);
  clock += 3 * DAY * 1000;
  const second = await jobs.settled(desk.backfill({ asset: 'BTC', days: 100 }).job.id);
  assert.equal(second.result.incremental, true);
  assert.ok(asked.at(-1) <= 6, `the second run asked for ${asked.at(-1)} days, not 100`);
  assert.equal(second.result.stored_rows, 103);
  const status = desk.status();
  assert.equal(status.series[0].series_id, 'crypto:coinbase:BTC-USD:1d');
  assert.equal(status.jobs.length, 2);
  const q = await desk.qualityCheck({ series_id: 'crypto:coinbase:BTC-USD:1d' });
  assert.equal(q.verdict, 'ok');
  const e = desk.exportData({ series_id: 'crypto:coinbase:BTC-USD:1d', format: 'csv' });
  assert.equal(e.rows, 103);
  assert.equal(statSync(e.path).mode & 0o777, 0o600);
  assert.ok(e.path.startsWith(join(home, 'exports')));
  assert.match(readFileSync(e.path, 'utf8').split('\n')[1], /^\d+,20\d\d-\d\d-\d\dT00:00:00\.000Z,1,2,1,1\.5,1,"crypto:coinbase:BTC-USD:1d","Coinbase",/, 'the price columns come first, then what each row carries about its source');
  assert.throws(() => desk.exportData({ series_id: 'crypto:coinbase:BTC-USD:1d', format: 'parquet' }), /parquet needs a dependency/);
  assert.throws(() => desk.exportData({ series_id: 'nope' }), /No stored series/);
});

test('jobs: a cancelled job reads cancelled, and a job left running when the process stopped reads interrupted', async t => {
  const home = mkdtempSync(join(tmpdir(), 'jobs-'));
  const jobs = createJobRunner({ home });
  let reopened;
  // Close both runners before the home goes: hooks run in the order they were added.
  t.after(() => { reopened?.close(); jobs.close(); rmSync(home, { recursive: true, force: true }); });
  const started = jobs.start('test', 'waits', ({ signal }) => new Promise((resolve, reject) => signal.addEventListener('abort', () => reject(new Error('stopped')))));
  jobs.cancel(started.id);
  assert.equal((await jobs.settled(started.id)).status, 'cancelled');
  const endless = jobs.start('test', 'never ends', () => new Promise(() => {}));
  // The process dies without close(): the next runner on this home must not report the job as still running.
  reopened = createJobRunner({ home });
  assert.equal(reopened.get(endless.id).status, 'interrupted');
  assert.equal(reopened.get(started.id).status, 'cancelled', 'a finished job keeps its status');
});

test('crypto spot is hedged: a slow Coinbase is raced by Binance after its p95, and the Binance series says so', async t => {
  const home = mkdtempSync(join(tmpdir(), 'series-hedge-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const sourceCalls = createSourceCalls({ home, tools: [], hedgeFloorMs: 20 });
  const rows = [{ time: 1_800_000_000, close: 75000 }, { time: 1_800_086_400, close: 76000 }];
  const coinbase = () => new Promise(resolve => setTimeout(() => resolve({ symbol: 'BTC-USD', source: 'Coinbase', rows }), 300));
  const binance = async ({ symbol }) => { assert.equal(symbol, 'BTC'); return { symbol: 'BTCUSDT', source: 'Binance spot public klines', note: 'Binance note.', rows }; };
  const jobs = createJobRunner({ home, now: () => NOW }), desk = createSeriesDesk({ home, jobs, now: () => NOW, readers: { coinbase, binance }, hedgeRead: sourceCalls.hedgeRead });
  t.after(() => { desk.close(); jobs.close(); sourceCalls.close(); });
  const started = Date.now(), out = await desk.getSeries({ asset: 'BTC', kind: 'crypto' });
  assert.ok(Date.now() - started < 200, 'the answer does not wait for Coinbase');
  assert.equal(out.venue, 'binance');assert.equal(out.series_id, 'crypto:binance:BTCUSDT:1d');
  assert.match(out.note, /Coinbase had not answered in time, so this is Binance's BTCUSDT series, quoted in USDT, not USD\. Binance note\./);
  const pair = await desk.getSeries({ asset: 'ETH-BTC', kind: 'crypto' }).catch(e => e);
  assert.ok(!(pair instanceof Error) && pair.venue === 'coinbase', 'a pair that Binance would quote differently is not hedged');
});
