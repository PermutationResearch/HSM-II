import assert from 'node:assert/strict';
import { createStockFlow } from '../stock-flow.mjs';
const aapl = '0x' + '1'.repeat(40), msft = '0x' + '2'.repeat(40), w1 = '0x' + 'a'.repeat(40), w2 = '0x' + 'b'.repeat(40);
const symbols = { [aapl]: 'AAPL', [msft]: 'MSFT' }, symbolFor = t => symbols[t] ?? null;
const tx = n => '0x' + n.toString(16).padStart(64, '0');
const clock = 1_800_000_000 + 150; // 150 s into a five-minute bucket
const fill = (id, age, over = {}) => ({ id, ts: clock - age, token: aapl, side: 'buy', usd: 100, wallet: w1, tx: tx(id.length), pool_verified: false, wallet_settlement_verified: false, ...over });
const flow = createStockFlow({ now: () => clock, bucketSeconds: 300, maxAgeSeconds: 24 * 3600 });
flow.ingestFills([
  fill('a', 30),                                                     // 5m, 15m, 1h
  fill('b', 120, { side: 'sell', usd: 40, wallet: w2 }),             // 5m, 15m, 1h
  fill('c', 600, { usd: 1000, pool_verified: true, wallet_settlement_verified: true }), // 15m, 1h; verified
  fill('d', 1200, { side: 'sell', usd: 300 }),                       // prior 15m, 1h
  fill('e', 2400, { usd: null }),                                    // 1h only, unpriced
  fill('f', 5000, { side: 'sell', usd: 70 }),                        // series only
  fill('g', 60, { token: msft, side: 'sell', usd: 500 }),
], symbolFor);

// 1. live windows count every observed leg, verified or pending, relative to now
{
  const v = flow.view(clock, { maxAgeSeconds: 6 * 3600 }), live = v.stocks.find(s => s.symbol === 'AAPL').live;
  assert.deepEqual(live.m5, { in_usd: 100, out_usd: 40, net_usd: 60, legs: 2, unpriced: 0, wallets: 2 });
  assert.deepEqual(live.m15, { in_usd: 1100, out_usd: 40, net_usd: 1060, legs: 3, unpriced: 0, wallets: 2 });
  assert.deepEqual(live.prev_m15, { in_usd: 0, out_usd: 300, net_usd: -300, legs: 1, unpriced: 0, wallets: 1 }, 'prior 15 minutes is the 15-30 minute slice');
  assert.deepEqual(live.h1, { in_usd: 1100, out_usd: 340, net_usd: 760, legs: 5, unpriced: 1, wallets: 2 }, 'an unpriced leg is counted, not valued');
  assert.deepEqual(live.largest_m15, { usd: 1000, side: 'buy', ts: clock - 600, tx: tx(1), verified: true });
  assert.equal(v.totals.buy_usd, 1000, 'the verified headline still counts only the verified leg');
  assert.equal(v.stocks.find(s => s.symbol === 'MSFT').live.m5.net_usd, -500);
  assert.deepEqual(v.live.m5, { in_usd: 100, out_usd: 540, net_usd: -440, legs: 3, unpriced: 0, wallets: 2 }, 'board totals span every stock');
}

// 2. the 2-hour series is 24 aligned five-minute buckets ending with the current partial bucket
{
  const v = flow.view(clock, { maxAgeSeconds: 6 * 3600 }), series = v.stocks.find(s => s.symbol === 'AAPL').live.series;
  assert.equal(series.length, 24);
  assert.equal(series.at(-1).ts, clock - 150, 'last bucket starts at the current bucket boundary');
  assert.equal(v.live.series_from, series[0].ts);
  assert.deepEqual(series.at(-1), { ts: clock - 150, in_usd: 100, out_usd: 40, net_usd: 60, legs: 2, unpriced: 0 });
  assert.equal(series.reduce((n, b) => n + b.legs, 0), 6, 'every AAPL leg inside two hours lands in exactly one bucket');
  assert.equal(series.find(b => b.ts <= clock - 5000 && clock - 5000 < b.ts + 300).net_usd, -70);
}

// 3. the live board does not depend on the selected window, and a quiet stock has zero windows
{
  const narrow = flow.view(clock, { maxAgeSeconds: 3600 }).stocks.find(s => s.symbol === 'AAPL').live;
  assert.equal(narrow.h1.legs, 5); assert.equal(narrow.series.reduce((n, b) => n + b.legs, 0), 6);
  const later = flow.view(clock + 3 * 3600, { maxAgeSeconds: 24 * 3600 }).stocks.find(s => s.symbol === 'AAPL').live;
  assert.equal(later, null, 'no leg inside the live horizon means no live block');
}
console.log('stock flow live board: 5m/15m/1h windows over all observed legs, prior 15m slice, unpriced counting, largest print, aligned 2h series, window independence passed');

// 4. observed wallet rankings count every leg as in / out; verified buyer / seller rankings stay verified-only
{
  const v = flow.view(clock, { maxAgeSeconds: 6 * 3600 });
  assert.deepEqual(v.top_observed_in.map(w => [w.wallet, w.in_usd, w.legs, w.verified_legs, w.unpriced]), [[w1, 1100, 6, 1, 1]], 'unverified and unpriced legs still rank the wallet');
  assert.deepEqual(v.top_observed_out.map(w => [w.wallet, w.out_usd]), [[w1, 870], [w2, 40]]);
  assert.deepEqual(v.top_observed_out[0].stocks, ['AAPL', 'MSFT'], 'a wallet lists every stock it touched');
  assert.equal(v.top_observed_in[0].net_usd, 1100 - 870);
  assert.deepEqual(v.top_buyers.map(w => [w.wallet, w.buy_usd]), [[w1, 1000]], 'verified buyer ranking still counts only the verified leg');
  assert.deepEqual(v.top_sellers, []);
}
console.log('stock flow observed wallets: in / out rankings over every leg, verified legs counted, verified rankings unchanged passed');
