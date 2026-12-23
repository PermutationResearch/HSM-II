// bitcoin-data.com (BGeometrics) daily files: rows are read by field and date, a file is kept for an hour because a
// keyless client gets 10 requests an hour, and the limit is named when it is hit. Fake responses in the measured shape.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createBgeometrics, parseBgeometrics } from '../sources/bgeometrics/bgeometrics.mjs';

const NOW = Date.parse('2026-11-19T07:00:00Z');
const ETF = [{ d: '2026-11-16', unixTs: '1794787200', etfBtcTotal: '639694.51563493' }, { d: '2024-01-12', unixTs: '1705017600', etfBtcTotal: '18869.72944419' }, { d: '2026-11-13', etfBtcTotal: null }, { d: 'soon', etfBtcTotal: '1' }, { d: '2026-11-12', etfBtcTotal: '' }];

test('rows are read by field, oldest first, and a row without a date or a number is left out', () => {
  assert.deepEqual(parseBgeometrics(ETF, 'etfBtcTotal'), [{ time: Date.parse('2024-01-12T00:00:00Z') / 1000, close: 18869.72944419 }, { time: Date.parse('2026-11-16T00:00:00Z') / 1000, close: 639694.51563493 }]);
  assert.throws(() => parseBgeometrics({ error: 'x' }, 'etfBtcTotal'), /unexpected shape/);
});

test('a file is fetched once an hour, the span is cut after the read, and the hourly limit is named', async () => {
  let clock = NOW; const asked = [];
  const bg = createBgeometrics({ now: () => clock, fetchImpl: async url => { asked.push(url); return new Response(JSON.stringify(url.endsWith('etf-btc-total') ? ETF : [{ d: '2026-11-17', openInterestFutures: '27298765646', binance: '1' }])); } });
  const etf = await bg.daily({ series: 'etf_btc_total', days: 30 });
  assert.deepEqual([etf.rows.length, etf.rows[0].close, etf.unit, etf.venue], [1, 639694.51563493, 'BTC', 'bgeometrics'], 'only rows inside the span');
  assert.equal((await bg.daily({ series: 'etf_btc_total', days: 4000 })).rows.length, 2);
  assert.deepEqual(asked, ['https://bitcoin-data.com/v1/etf-btc-total'], 'the second read used the kept file');
  assert.deepEqual((await bg.daily({ series: 'open_interest_futures', days: 30 })).rows.map(r => r.close), [27298765646], 'the total, not a venue column');
  clock += 61 * 60_000; await bg.daily({ series: 'etf_btc_total' });
  assert.equal(asked.length, 3, 'after an hour the file is read again');
  await assert.rejects(bg.daily({ series: 'miner_reserves' }), /series must be one of etf_btc_total, open_interest_futures/);
  await assert.rejects(createBgeometrics({ fetchImpl: async () => new Response('{}', { status: 429 }) }).daily({ series: 'etf_btc_total' }), /10 requests an hour/);
  await assert.rejects(createBgeometrics({ fetchImpl: async () => new Response('{}', { status: 403 }) }).daily({ series: 'etf_btc_total' }), /HTTP 403 for etf-btc-total/);
});
