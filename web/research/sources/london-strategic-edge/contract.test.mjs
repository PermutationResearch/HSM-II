// Synthetic values in the documented v3 response shapes; no vendor dataset or real API key ships here.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createLse, createTools } from './london-strategic-edge.mjs';

const KEY = 'test-personal-key', AT = Date.parse('2026-11-17T23:00:00Z');
const dates = { from: '2026-01-01', to: '2026-01-02' };
const priceArgs = { market: 'us_stocks', symbol: 'AAPL', ...dates };
const macroArgs = { code: 'US.fixture', ...dates };
const CSV = '"time","open","high","low","close","volume","trades","date"\n"2026-01-01 14:30:00",10,12,9,11,0,0,"2026-01-01"\n"2026-01-02 14:30:00",11,13,10,12,15,3,"2026-01-02"\n';
const exportResponse = (body = CSV, headers = {}) => new Response(body, { headers: { 'content-type': 'text/csv', 'content-length': String(Buffer.byteLength(body)), 'x-checksum-sha256': createHash('sha256').update(body).digest('hex'), 'x-export-rows': '2', 'x-lse3-adjusted': '1', 'x-export-id': 'fixture-export', ...headers } });
const identity = { code: 'US.fixture', name: 'Synthetic macro observation', country: 'US', unit: 'index points', frequency: 'monthly', frequency_source: 'recorded', first: '2020-01-01', last: '2026-01-02', stored_records: 3, latest_value: 0 };
const catalogue = (rows = [identity], extra = {}) => ({ kind: 'observation', series: rows, count: rows.length, total: rows.length, limit: 1, offset: 0, ...extra });
const reader = (fetchImpl, extra = {}) => createLse({ apiKey: KEY, now: () => AT, fetchImpl, ...extra });
const macroReader = (rows, extra = {}, meta = identity) => reader(async url => new URL(url).pathname === '/v3/macro' ? Response.json(catalogue([meta])) : Response.json({ kind: 'observation', code: meta.code, columns: ['day', 'value'], rows, ...extra }));

test('prices use one bounded authenticated export, verify its checksum, and keep UTC and session dates distinct', async () => {
  let calls = 0;
  const r = await reader(async (url, options) => {
    calls++; assert.equal(url.origin, 'https://download.londonstrategicedge.com'); assert.equal(url.pathname, '/v3/export');
    assert.deepEqual(Object.fromEntries(url.searchParams), { ...priceArgs, timeframe: '1d', adjusted: '1', data: 'candles', format: 'csv' });
    assert.equal(options.headers['X-API-Key'], KEY); assert.equal(options.redirect, 'error'); assert.ok(options.signal); assert.ok(!url.href.includes(KEY));
    return exportResponse();
  }).priceHistory(priceArgs);
  assert.equal(calls, 1); assert.equal(r.checksum_verified, true); assert.equal(r.export_id, 'fixture-export');
  assert.equal(r.rows[0].time, Date.parse('2026-01-01T14:30:00Z') / 1000); assert.equal(r.rows[0].session_date, '2026-01-01');
  assert.deepEqual([r.rows[0].close, r.rows[0].volume, r.rows[0].trades], [11, 0, 0]);
  assert.equal(r.source_as_of, null); assert.equal(r.currency, null); assert.equal(r.fetched_at, new Date(AT).toISOString());
  assert.match(r.note, /not guaranteed official exchange/); assert.match(r.note, /Personal research only/); assert.ok(!JSON.stringify(r).includes(KEY));
});

test('a result limit exposes the full received count and continuation date rather than claiming a complete window', async () => {
  const r = await reader(async () => exportResponse()).priceHistory({ ...priceArgs, limit: 1 });
  assert.deepEqual([r.returned, r.rows_in_window, r.partial, r.coverage.next_from], [1, 2, true, '2026-01-02']);
});

test('missing and nonnumeric measurements stay null while zero and negative macro values survive', async () => {
  const values = [null, '', false, 'bad', '\\N', 0, -1.5];
  const rows = values.map((value, i) => ({ day: `2026-01-0${i + 1}`, value }));
  const r = await macroReader(rows).macroSeries({ ...macroArgs, to: '2026-01-07' });
  assert.deepEqual(r.rows.map(x => x.value), [null, null, null, null, null, 0, -1.5]);
  const p = await reader(async () => exportResponse(CSV.replace(',11,0,0,', ',\\N,,0,'))).priceHistory(priceArgs);
  assert.deepEqual([p.rows[0].close, p.rows[0].volume, p.rows[0].trades], [null, null, 0]);
});

test('macro history carries independently retrieved catalogue units, frequency and provenance without claiming release time', async () => {
  const r = await macroReader([{ day: '2026-01-01', value: 0 }, { day: '2026-01-02', value: 1 }]).macroSeries({ ...macroArgs, limit: 1 });
  assert.equal(r.series.unit, 'index points'); assert.equal(r.series.frequency_source, 'recorded');
  assert.deepEqual([r.partial, r.rows_in_window, r.coverage.next_from], [true, 2, '2026-01-02']);
  assert.match(r.coverage.time_basis, /not release\/publication time/); assert.equal(r.source_as_of, null);
  assert.notEqual(r.source_sha256, r.catalogue_provenance.source_sha256);
  const unknown = await macroReader([], {}, { ...identity, unit: null, frequency: null }).macroSeries(macroArgs);
  assert.equal(unknown.series.unit, null); assert.equal(unknown.series.frequency, null); assert.deepEqual(unknown.rows, []);
});

test('bond yields read close as the value and retain negative yields', async () => {
  const r = await reader(async url => new URL(url).pathname === '/v3/macro' ? Response.json({ ...catalogue([{ ...identity, code: 'TEST10Y', unit: 'percent' }]), kind: 'yield' }) : Response.json({ kind: 'yield', code: 'TEST10Y', columns: ['day', 'close'], rows: [{ day: '2026-01-01', close: -0.5 }] })).macroSeries({ ...macroArgs, kind: 'yield', code: 'TEST10Y' });
  assert.equal(r.rows[0].value, -0.5); assert.equal(r.series.unit, 'percent');
});

test('instrument and macro catalogues preserve paging, availability and empty search results', async () => {
  const r = await reader(async url => { assert.equal(url.searchParams.get('q'), 'apple'); return Response.json({ market: 'us_stocks', pairs: [{ folder: 'us_stocks', symbol: 'AAPL', name: 'Synthetic instrument', active: true, availability: { candles: { available: null, reason: 'not checked' } } }], count: 1, total: 3, limit: 1, offset: 0 }); }).instruments({ query: 'apple', limit: 1 });
  assert.deepEqual([r.partial, r.next_offset, r.total], [true, 1, 3]); assert.equal(r.rows[0].availability.candles.available, null);
  const empty = await reader(async () => Response.json({ market: 'us_stocks', pairs: [], count: 0, total: 0, limit: 10, offset: 0 })).instruments(); assert.deepEqual(empty.rows, []);
  const m = await reader(async url => { assert.equal(url.searchParams.get('country'), 'US'); return Response.json(catalogue([identity], { limit: 10 })); }).macroSearch({ country: 'US', query: 'inflation' });
  assert.equal(m.rows[0].unit, 'index points'); assert.equal(m.rows[0].latest_value, 0);
});

for (const [label, headers] of [['checksum', { 'x-checksum-sha256': '0'.repeat(64) }], ['length', { 'content-length': '1' }], ['row count', { 'x-export-rows': '3' }], ['adjustment', { 'x-lse3-adjusted': '0' }]]) {
  test(`an export with a mismatched ${label} is refused`, async () => { await assert.rejects(reader(async () => exportResponse(CSV, headers)).priceHistory(priceArgs), /does not match|is missing/); });
}

test('wrong identities, changed columns, duplicate dates and observations outside the request are refused', async () => {
  await assert.rejects(reader(async () => Response.json({ market: 'crypto' })).instruments(), /another market/);
  await assert.rejects(reader(async () => Response.json(catalogue([{ ...identity, code: 'OTHER' }]))).macroSeries(macroArgs), /no exact/);
  await assert.rejects(macroReader([], { code: 'OTHER' }).macroSeries(macroArgs), /another series/);
  await assert.rejects(macroReader([], { columns: ['date', 'value'] }).macroSeries(macroArgs), /contract changed/);
  await assert.rejects(macroReader([{ day: '2026-01-01', value: 1 }, { day: '2026-01-01', value: 2 }]).macroSeries(macroArgs), /duplicate/);
  await assert.rejects(macroReader([{ day: '2025-12-01', value: 1 }]).macroSeries(macroArgs), /outside/);
  await assert.rejects(reader(async () => exportResponse(CSV.replace('"close"', '"closing"'))).priceHistory(priceArgs), /columns changed/);
  await assert.rejects(reader(async () => exportResponse(CSV.replace('2026-01-02 14:30:00', 'not a time'))).priceHistory(priceArgs), /UTC timestamp/);
});

test('bad input and an absent key fail before a request; paid feeds and intraday candles are outside this adapter', async () => {
  const r = reader(() => assert.fail('bad input fetched'));
  for (const args of [{ market: 'cme' }, { timeframe: '1m' }, { from: '2026-02-30' }, { from: '2026-01-03' }, { from: '1900-01-01' }, { adjusted: 'true' }, { limit: 0 }]) await assert.rejects(r.priceHistory({ ...priceArgs, ...args }));
  await assert.rejects(r.macroSeries({ ...macroArgs, kind: 'release' }));
  await assert.rejects(r.macroSearch({ country: 'usa' }));
  await assert.rejects(reader(() => assert.fail('missing key fetched'), { apiKey: '' }).instruments(), /not configured/);
});

test('local key-file configuration is lazy and never appears in a returned result', async t => {
  const home = mkdtempSync(join(tmpdir(), 'lse-key-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  mkdirSync(join(home, 'credentials'), { mode: 0o700 }); writeFileSync(join(home, 'credentials', 'lse-api-key'), KEY + '\n', { mode: 0o600 });
  const r = createLse({ env: {}, home, fetchImpl: async (url, options) => { assert.equal(options.headers['X-API-Key'], KEY); return Response.json({ market: 'us_stocks', pairs: [], count: 0, total: 0, limit: 10, offset: 0 }); } });
  assert.ok(!JSON.stringify(await r.instruments()).includes(KEY));
});

test('HTTP and transport failures stay failures, with no retry or echoed credential', async () => {
  let calls = 0;
  await assert.rejects(reader(async () => { calls++; return Response.json({ code: 'key-unknown', message: KEY }, { status: 401 }); }).instruments(), e => /HTTP 401 \(key-unknown\)/.test(e.message) && !e.message.includes(KEY));
  assert.equal(calls, 1);
  await assert.rejects(reader(async () => Response.json({ code: KEY }, { status: 403 })).instruments(), e => !e.message.includes(KEY));
  await assert.rejects(reader(async () => Response.json({ code: 'calls-exhausted' }, { status: 429, headers: { 'retry-after': '30' } })).instruments(), /retry after 30 seconds/);
  await assert.rejects(reader(async () => { throw Error(KEY); }).instruments(), e => !e.message.includes(KEY));
  await assert.rejects(reader(async () => new Response('not json')).instruments(), /invalid JSON/);
  await assert.rejects(reader(async () => new Response('x'.repeat(4 * 1024 * 1024 + 1))).instruments(), /exceeded 4 MiB/);
});

test('factory describes exactly four read-only bounded tools and performs no eager I/O', () => {
  const tools = createTools({ apiKey: '', fetchImpl: () => assert.fail('eager fetch') });
  assert.deepEqual(tools.map(t => t.name), ['search_lse_instruments', 'get_lse_price_history', 'search_lse_macro_series', 'get_lse_macro_series']);
  for (const t of tools) { assert.equal(t.annotations.readOnlyHint, true); assert.equal(t.annotations.destructiveHint, false); assert.equal(t.annotations.openWorldHint, true); assert.equal(t.inputSchema.additionalProperties, false); }
});
