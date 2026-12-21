import test from 'node:test';
import assert from 'node:assert/strict';
import { createComposerContext, composerSymbols } from '../research/composer-context.mjs';

const date = text => Date.parse(text) / 1000;
const observed = date('2026-11-29T17:00:00Z');
function chart(symbol, extra = {}) {
  return { symbol, name: `${symbol} company`, currency: 'USD', source: 'Fixture market data',
    observed_at: observed, last_price: 110, last_time: date('2026-11-27T21:00:00Z'),
    rows: [{ time: date('2026-11-26T14:30:00Z'), close: 100 }, { time: date('2026-11-27T14:30:00Z'), close: 108 }], ...extra };
}
function evidence() {
  const records = [];
  return { records, put: record => { records.push(record); return `ev_${records.length.toString(16).padStart(16, '0')}`; } };
}

test('requires a bounded list of ticker symbols and deduplicates in the requested order', () => {
  assert.deepEqual(composerSymbols('spot,NFLX,SPOT'), ['SPOT', 'NFLX']);
  for (const value of [null, '', '../file', 'NVDA,,SPOT', 'A,B,C,D,E']) assert.throws(() => composerSymbols(value), /one to four/);
});

test('returns retained market prices with the previous session reference, not the unfinished daily bar', async () => {
  const store = evidence(), input = chart('NVDA');
  const context = createComposerContext({ equityReader: async () => input, evidenceStore: store, now: () => observed * 1000 });
  const { companies: [company] } = await context.context('NVDA');
  assert.equal(company.price.value, 110);
  assert.ok(Math.abs(company.price.change_pct - 10) < 1e-10);
  assert.equal(company.price.change_label, 'vs previous session close');
  assert.equal(company.price.change_from, date('2026-11-26T14:30:00Z'));
  assert.equal(company.price.at, date('2026-11-27T21:00:00Z'));
  assert.equal(company.price.currency, 'USD');
  assert.deepEqual(store.records[0], { tool: 'yahoo_chart', args: { symbol: 'NVDA', interval: '1d', days: 30 }, payload: input });
  assert.equal(company.price.evidence_id, 'ev_0000000000000001');
  assert.equal(company.chart.title, 'Price history · last 30 days');
  assert.deepEqual(company.chart.rows.map(row => row.value), [100, 108]);
  assert.equal(company.chart.evidence_id, company.price.evidence_id);
  assert.equal(company.latest_event, null); assert.equal(company.upcoming_event, null); assert.equal(company.slide, null);
  assert.ok(company.missing.some(reason => reason.includes('analyst consensus')));
});

test('a missing quote falls back to a timestamped positive daily close with an explicit label', async () => {
  const context = createComposerContext({ equityReader: async () => chart('SPOT', { last_price: null, last_time: null }), evidenceStore: evidence() });
  const { companies: [company] } = await context.context('SPOT');
  assert.equal(company.price.value, 108); assert.equal(company.price.label, 'Latest daily candle close');
  assert.equal(company.price.at, date('2026-11-27T14:30:00Z'));
  assert.ok(Math.abs(company.price.change_pct - 8) < 1e-10);
});

test('zero and missing prices stay unavailable and do not become zero-dollar quotes', async () => {
  const context = createComposerContext({ equityReader: async symbol => chart(symbol.symbol, { last_price: 0, rows: [{ time: observed, close: 0 }, { time: observed + 1, close: null }] }), evidenceStore: evidence() });
  const { companies: [company] } = await context.context('NFLX');
  assert.equal(company.price, null); assert.equal(company.chart, null); assert.equal(company.status, 'unavailable');
  assert.ok(company.missing.some(reason => reason.includes('no positive price')));
});

test('one failing company does not discard another company or manufacture event data', async () => {
  const context = createComposerContext({ equityReader: async ({ symbol }) => { if (symbol === 'NFLX') throw Error('Provider down'); return chart(symbol); }, evidenceStore: evidence() });
  const result = await context.context('SPOT,NFLX');
  assert.equal(result.companies[0].price.value, 110);
  assert.equal(result.companies[1].status, 'unavailable'); assert.equal(result.companies[1].price, null);
  assert.equal(result.companies[1].latest_event, null); assert.equal(result.companies[1].upcoming_event, null);
});

test('a reader response for another instrument or unretained evidence yields no price', async () => {
  const wrong = createComposerContext({ equityReader: async () => chart('NVDA'), evidenceStore: evidence() });
  assert.equal((await wrong.context('SPOT')).companies[0].price, null);
  const lost = createComposerContext({ equityReader: async () => chart('SPOT'), evidenceStore: { put: () => null } });
  assert.equal((await lost.context('SPOT')).companies[0].price, null);
});

test('identical concurrent reads share completion and cached values preserve their original observation time', async () => {
  let resolveRead, calls = 0, clock = observed * 1000;
  const input = new Promise(resolve => { resolveRead = resolve; });
  const context = createComposerContext({ equityReader: async () => { calls++; return input; }, evidenceStore: evidence(), now: () => clock });
  const first = context.context('SPOT'), second = context.context('SPOT');
  resolveRead(chart('SPOT'));
  const initial = await first;
  assert.deepEqual(await second, initial); assert.equal(calls, 1);
  clock += 30_000;
  assert.deepEqual(await context.context('SPOT'), initial); assert.equal(calls, 1);
  clock += 31_000;
  assert.equal((await context.context('SPOT')).observed_at, observed + 61); assert.equal(calls, 2);
});

test('crypto context names the actual quote currency and uses the existing series reader', async () => {
  const calls = [], context = createComposerContext({ seriesReader: async args => { calls.push(args); return chart('BTCUSDT', { source: 'Binance candles', currency: null, last_price: null }); }, evidenceStore: evidence() });
  const { companies: [company] } = await context.context('BTC');
  assert.deepEqual(calls, [{ asset: 'BTC', kind: 'crypto', interval: '1d', days: 30 }]);
  assert.equal(company.price.currency, 'USDT'); assert.equal(company.price.source, 'Binance candles');
  assert.equal(company.price.change_label, 'vs previous daily candle close');
});
