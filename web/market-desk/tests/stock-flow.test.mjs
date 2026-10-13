import assert from 'node:assert/strict';
import { createStockFlow } from '../stock-flow.mjs';
const aapl = '0x' + '1'.repeat(40), msft = '0x' + '2'.repeat(40), meme = '0x' + '3'.repeat(40), w1 = '0x' + 'a'.repeat(40), w2 = '0x' + 'b'.repeat(40);
const symbols = { [aapl]: 'AAPL', [msft]: 'MSFT' };
let clock = 100_000;
const flow = createStockFlow({ now: () => clock, bucketSeconds: 60, maxAgeSeconds: 3 * 3600, maxFills: 5 });
const fill = (id, over = {}) => ({ id, ts: clock - 30, token: aapl, side: 'buy', usd: 100, amount: 1, wallet: w1, tx: '0x' + 'c'.repeat(64), pool_verified: true, wallet_settlement_verified: true, canonicality: 'safe', ...over });
flow.ingestFills([fill('a'), fill('a'), fill('b', { side: 'sell', usd: 40, wallet: w2, ts: clock - 20 }), fill('c', { token: meme, usd: 999 }), fill('d', { token: msft, usd: null, ts: clock - 4000 }), fill('e', { ts: clock + 500 })], t => symbols[t] ?? null);
let v = flow.view();
assert.equal(v.totals.trades, 3, 'dedup by id, non-official tokens and future rows excluded, unpriced rows retained');
assert.equal(v.totals.buy_usd, 100); assert.equal(v.totals.sell_usd, 40); assert.equal(v.totals.net_usd, 60); assert.equal(v.totals.unpriced, 1);
assert.equal(v.totals.buyers, 1); assert.equal(v.totals.sellers, 1); assert.equal(v.totals.stocks_traded, 2); assert.equal(v.totals.verified_trades, 3);
assert.ok(Math.abs(v.totals.buy_share_pct - 100 * 100 / 140) < 1e-9);
assert.equal(v.stocks[0].symbol, 'AAPL'); assert.equal(v.stocks[0].net_usd, 60); assert.equal(v.stocks[0].buyers, 1); assert.equal(v.stocks[0].sellers, 1);
assert.ok(Math.abs(v.stocks[0].share_pct - 100) < 1e-9, 'unpriced MSFT contributes no volume share');
assert.equal(v.most_bought[0].symbol, 'AAPL'); assert.equal(v.most_sold[0].symbol, 'AAPL'); assert.deepEqual(v.net_delta.map(r => r.symbol), ['AAPL']);
assert.equal(v.top_buyers[0].wallet, w1); assert.equal(v.top_sellers[0].wallet, w2); assert.deepEqual(v.top_buyers[0].stocks, ['AAPL', 'MSFT'], 'wallet rows list every stock they touched');
assert.equal(v.buckets.length, 2, 'the old MSFT fill sits in its own interval'); assert.equal(v.buckets.at(-1).net_usd, 60); assert.equal(v.buckets[0].ts % 60, 0); assert.equal(v.buckets[0].unpriced, 1);
// hour-over-hour delta: MSFT unpriced fill sits in the previous hour; a priced AAPL sell there flips the delta
flow.ingestFills([fill('f', { side: 'sell', usd: 500, ts: clock - 5000 })], t => symbols[t] ?? null);
v = flow.view();
assert.equal(v.stocks[0].net_usd_1h, 60); assert.equal(v.stocks[0].net_usd_prev_1h, -500); assert.equal(v.stocks[0].delta_net_1h, 560);
assert.equal(v.stocks[0].volume_usd_prev_1h, 500);
// narrower window hides older rows without pruning them
assert.equal(flow.view(clock, { maxAgeSeconds: 3600 }).totals.trades, 2); assert.equal(flow.view().window.retained_fills, 4);
// cap keeps the newest
flow.ingestFills([fill('g', { ts: clock - 10 }), fill('h', { ts: clock - 5 })], t => symbols[t] ?? null);
assert.equal(flow.size().fills, 5, 'fill cap enforced'); assert.equal(flow.view().stocks.find(s => s.symbol === 'AAPL').sell_usd, 40, 'the cap drops the oldest fill first');
// issuance: mints and burns of official tokens only, priced by the supplied quote
const ZERO = '0x' + '0'.repeat(64), TRANSFER = '0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef';
const log = (address, from, to, amount) => ({ address, topics: [TRANSFER, from, to], data: '0x' + BigInt(amount).toString(16).padStart(64, '0'), transactionHash: '0x' + 'd'.repeat(64) });
const pad = a => '0x' + a.slice(2).padStart(64, '0');
const issuer = t => t === aapl ? { symbol: 'AAPL', decimals: 18 } : null;
const transfers = [log(aapl, ZERO, pad(w1), 2n * 10n ** 18n), log(aapl, pad(w1), ZERO, 10n ** 18n), log(meme, ZERO, pad(w1), 10n ** 18n), log(aapl, pad(w1), pad(w2), 10n ** 18n), { address: aapl, topics: [TRANSFER, ZERO], data: '0x1' }];
flow.ingestTransfers(clock - 15, transfers, issuer);
v = flow.view(clock, { quoteFor: t => t === aapl ? 200 : null });
assert.equal(v.totals.mints, 1); assert.equal(v.totals.burns, 1); assert.equal(v.totals.minted_usd, 400); assert.equal(v.totals.burned_usd, 200);
assert.equal(v.issuance[0].net_usd, 200); assert.equal(v.issuance[0].minted, 2);
const bare = createStockFlow({ now: () => clock, maxAgeSeconds: 3 * 3600 }); bare.ingestTransfers(clock - 15, transfers, issuer);
assert.equal(bare.view(clock, { quoteFor: () => null }).issuance[0].net_usd, null, 'unpriced issuance has no USD net');
clock += 4 * 3600; flow.ingestFills([], () => null);
assert.equal(flow.view().totals.trades, 0); assert.equal(flow.view().totals.mints, 0, 'age window prunes fills and issuance');
assert.match(v.note, /not verified spending/);
console.log('stock flow: admission, dedup, totals, per-stock and per-wallet flow, hour-over-hour delta, buckets, window, cap, issuance and pruning passed');
