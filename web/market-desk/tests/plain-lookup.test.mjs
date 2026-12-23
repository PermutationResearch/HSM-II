// Plain lookups (owner, 2026-11-22): a question that is nothing but a read of one known coin's order book, price,
// funding, chart or liquidations names that one read; anything with more to it is left to the model.
import test from 'node:test';
import assert from 'node:assert/strict';
import { plainLookup, plainSummary } from '../research/plain-lookup.mjs';

test('a plain lookup names its one read, however it is phrased', () => {
  const read = q => { const r = plainLookup(q); return r && [r.name, r.args]; };
  assert.deepEqual(read('Show me the BTC order book.'), ['get_backpack_depth', { symbol: 'BTC_USDC' }], 'the example button');
  assert.deepEqual(read('order book for eth'), ['get_backpack_depth', { symbol: 'ETH_USDC' }]);
  assert.deepEqual(read('BTC price'), ['get_coingecko_quotes', { ids: ['bitcoin'] }]);
  assert.deepEqual(read('How much is bitcoin?'), ['get_coingecko_quotes', { ids: ['bitcoin'] }]);
  assert.deepEqual(read("What's the SOL funding rate"), ['get_funding', { symbol: 'SOL' }]);
  assert.deepEqual(read('BTC price chart'), ['get_hyperliquid_candles', { coin: 'BTC', interval: '1h', days: 1 }], 'a price chart is a chart');
  assert.deepEqual(read('$HYPE liquidations'), ['liquidation_history', { coin: 'HYPE' }]);
});

test('anything that needs thought, a window or an unknown coin is left to the model', () => {
  for (const q of ['Why is BTC down?', 'Compare BTC and ETH funding', 'Show ETH long vs short liquidations over the last 2 days, hourly.',
    'BTC price and what it means for miners', 'the price', 'me price', 'FOO price', 'Review my saved paper signals.', '', 'BTC'])
    assert.equal(plainLookup(q), null, q);
  assert.equal(plainLookup(`BTC price ${'x'.repeat(80)}`), null, 'a long question is never a plain lookup');
});

test('each read answers in one line from its own figures, and says nothing when a figure is missing', () => {
  const say = (q, data) => plainSummary(plainLookup(q), data);
  assert.equal(say('BTC order book', { best_bid: 61000, best_ask: 61010 }), 'BTC on Backpack: best bid 61,000, best ask 61,010, spread 10.');
  assert.equal(say('BTC price', { rows: [{ price: 61169, change_24h_pct: 1.9631 }] }), 'BTC is $61,169 (+1.96% over 24 hours) on CoinGecko.');
  assert.equal(say('BTC funding', { venue: 'hyperliquid', interval_hours: 1, current: { rate_pct: -0.00015967 }, mean_annualized_pct: 5.3137, history: Array(168).fill({}) }),
    'BTC funding on Hyperliquid: -0.00016% per hour now; +5.31% a year on average over the last 168 payments.');
  assert.equal(say('BTC chart', { last_close: 61230, change_pct: 2.2238, period_high: 61646, period_low: 58739, covered_days: 1 }), 'BTC last traded 61,230 on Hyperliquid, +2.22% over the last day, range 58,739 to 61,646.');
  assert.equal(say('BTC liquidations', { covered: true, long_usd: 18190000, short_usd: 47130000, from: 0, to: 86400 }), 'BTC liquidations over the last 24 hours on Coinalyze: longs $18.19M, shorts $47.13M.');
  assert.equal(say('BTC liquidations', { covered: false, note: 'no data' }), null, 'no data is never shown as zero');
  assert.equal(say('BTC order book', { best_bid: null, best_ask: 61010 }), null, 'an empty side gives no line');
});
