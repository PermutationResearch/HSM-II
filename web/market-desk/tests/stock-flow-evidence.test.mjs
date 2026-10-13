import assert from 'node:assert/strict';
import { createStockFlow, createRollingWindow } from '../stock-flow.mjs';
const aapl = '0x' + '1'.repeat(40), msft = '0x' + '2'.repeat(40), w1 = '0x' + 'a'.repeat(40), w2 = '0x' + 'b'.repeat(40), w3 = '0x' + 'c'.repeat(40);
const symbols = { [aapl]: 'AAPL', [msft]: 'MSFT' }, symbolFor = t => symbols[t] ?? null;
const tx = n => '0x' + n.toString(16).padStart(64, '0');
let clock = 100_000;
const fresh = (over = {}) => createStockFlow({ now: () => clock, bucketSeconds: 60, maxAgeSeconds: 3 * 3600, ...over });
const fill = (id, over = {}) => ({ id, ts: clock - 30, token: aapl, side: 'buy', usd: 100, amount: 1, wallet: w1, tx: tx(1), pool_verified: true, wallet_settlement_verified: true, canonicality: 'safe', ...over });

// 1. headline flow and rankings count verified legs only; the rest is reported apart
{
  const flow = fresh();
  flow.ingestFills([
    fill('v-buy'),
    fill('u-buy', { usd: 900, wallet: w2, wallet_settlement_verified: false }),
    fill('u-sell', { side: 'sell', usd: 700, wallet: w3, pool_verified: false }),
    fill('u-unpriced', { usd: null, wallet: w3, pool_verified: false }),
    fill('only-unverified', { token: msft, usd: 5000, wallet: w2, pool_verified: false, wallet_settlement_verified: false }),
  ], symbolFor);
  const v = flow.view();
  assert.equal(v.totals.buy_usd, 100, 'unverified buy legs are not "bought"');
  assert.equal(v.totals.sell_usd, 0, 'unverified sell legs are not "sold"');
  assert.equal(v.totals.net_usd, 100);
  assert.equal(v.totals.trades, 1); assert.equal(v.totals.verified_trades, 1); assert.equal(v.totals.legs_observed, 5);
  assert.equal(v.totals.volume_usd, 100); assert.equal(v.totals.buyers, 1); assert.equal(v.totals.sellers, 0); assert.equal(v.totals.stocks_traded, 1);
  assert.deepEqual(v.totals.unverified, { in_usd: 5900, out_usd: 700, in_legs: 3, out_legs: 1, unpriced: 1, legs: 4 });
  assert.deepEqual(v.top_buyers.map(w => w.wallet), [w1], 'a wallet seen only in unverified legs cannot rank as a buyer');
  assert.deepEqual(v.top_sellers, [], 'unverified sellers are not ranked');
  assert.deepEqual(v.most_bought.map(r => [r.symbol, r.buy_usd]), [['AAPL', 100]]);
  assert.deepEqual(v.most_sold, []); assert.deepEqual(v.net_delta.map(r => r.symbol), ['AAPL']);
  const msftRow = v.stocks.find(r => r.symbol === 'MSFT');
  assert.ok(msftRow, 'a stock with only unverified legs is still listed'); assert.equal(msftRow.net_usd, 0); assert.equal(msftRow.trades, 0);
  assert.equal(msftRow.unverified_in_usd, 5000); assert.equal(msftRow.last_ts, null, 'no verified trade, no last-trade time');
  assert.equal(msftRow.last_observed_ts, clock - 30, 'pending legs still have a visible last-observed time');
  assert.equal(v.stocks[0].symbol, 'MSFT', 'stock activity table leads with the largest observed flow');
  assert.equal(v.totals.top3_share_pct, 100, 'verified concentration still uses verified volume');
  assert.equal(v.stocks.find(r => r.symbol === 'AAPL').unverified_out_usd, 700);
  assert.equal(v.buckets.reduce((sum, b) => sum + b.trades, 0), 1); assert.equal(v.buckets.reduce((sum, b) => sum + b.unverified_legs, 0), 4);
  assert.equal(v.buckets.reduce((sum, b) => sum + b.unverified_in_usd, 0), 5900, 'observed in volume is available by interval');
  assert.equal(v.buckets.reduce((sum, b) => sum + b.unverified_out_usd, 0), 700, 'observed out volume is available by interval');
  assert.match(v.note, /verified/);
  // re-ingesting the same id with weaker evidence never downgrades a verified leg
  flow.ingestFills([fill('v-buy', { usd: 100, pool_verified: false })], symbolFor);
  assert.equal(flow.view().totals.buy_usd, 100);
}

// 3. issuance: event-time price only; never a stale current quote, never null-as-zero
{
  const flow = fresh(), logs = [{ address: aapl, topics: ['0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef', '0x' + '0'.repeat(64), '0x' + '0'.repeat(24) + w1.slice(2)], data: '0x' + (2n * 10n ** 18n).toString(16).padStart(64, '0'), transactionHash: tx(9), logIndex: '0x1', blockNumber: '0x64' }];
  flow.ingestTransfers(clock - 10, logs, t => symbols[t] ? { symbol: symbols[t], decimals: 18 } : null, { priceFor: () => 210 });
  assert.equal(flow.view().totals.minted_usd, 420, 'priced with the quote observed at ingest');
  assert.equal(flow.view(clock + 3600, { quoteFor: () => 999 }).totals.minted_usd, 420, 'a later quote never reprices an event');
  const old = fresh(); old.ingestTransfers(clock - 3600, logs.map(l => ({ ...l, logIndex: '0x2' })), t => ({ symbol: 'AAPL', decimals: 18 }), { priceFor: () => 210 });
  const oldView = old.view(clock, { quoteFor: () => 999 });
  assert.equal(oldView.issuance[0].net_usd, null, 'an hour-old mint is not priced at the current quote'); assert.equal(oldView.totals.issuance_unpriced, 1);
  const unquoted = fresh(); unquoted.ingestTransfers(clock - 10, logs, t => ({ symbol: 'AAPL', decimals: 18 }));
  assert.equal(unquoted.view(clock, { quoteFor: () => null }).issuance[0].net_usd, null, 'a null quote (no token conversion) leaves the event unpriced');
  assert.equal(unquoted.view(clock, { quoteFor: () => 205 }).issuance[0].minted_usd, 410, 'a recent event may take the supplied quote once');
  assert.equal(unquoted.view(clock, { quoteFor: () => null }).issuance[0].minted_usd, 410, 'and keeps it: no flip back to unpriced');
  // 10. dedupe by tx + logIndex; unkeyed logs cannot be deduplicated
  const dedupe = fresh(), twice = () => dedupe.ingestTransfers(clock - 10, logs, t => ({ symbol: 'AAPL', decimals: 18 }));
  twice(); twice(); assert.equal(dedupe.view().totals.mints, 1, 'the same block ingested twice counts once');
  dedupe.ingestTransfers(clock - 10, [{ ...logs[0], logIndex: '0x2' }], t => ({ symbol: 'AAPL', decimals: 18 }));
  assert.equal(dedupe.view().totals.mints, 2, 'another log in the same transaction is a different event');
  dedupe.ingestTransfers(clock - 10, [{ ...logs[0], logIndex: undefined, key: 'caller-key' }, { ...logs[0], logIndex: undefined, key: 'caller-key' }], t => ({ symbol: 'AAPL', decimals: 18 }));
  assert.equal(dedupe.view().totals.mints, 3, 'a caller-supplied key deduplicates too');
  // size cap
  const capped = fresh({ maxIssuance: 3 });
  for (let i = 0; i < 6; i++) capped.ingestTransfers(clock - 100 + i, [{ ...logs[0], logIndex: '0x' + (10 + i).toString(16) }], t => ({ symbol: 'AAPL', decimals: 18 }));
  assert.equal(capped.size().issuance, 3, 'issuance is capped, oldest first');
}

// 10. reorg: dropFromBlock removes fills and issuance at or above the block
{
  const flow = fresh();
  flow.ingestFills([fill('b10', { block: 10 }), fill('b11', { block: 11, side: 'sell', usd: 40 }), fill('b12', { block: 12, usd: 7 }), fill('nob')], symbolFor);
  const log = (n, block) => ({ address: aapl, topics: ['0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef', '0x' + '0'.repeat(64), '0x' + '0'.repeat(24) + w1.slice(2)], data: '0x' + (10n ** 18n).toString(16).padStart(64, '0'), transactionHash: tx(n), logIndex: '0x0', blockNumber: '0x' + block.toString(16) });
  flow.ingestTransfers(clock - 5, [log(20, 10), log(21, 11)], () => ({ symbol: 'AAPL', decimals: 18 }));
  assert.deepEqual(flow.dropFromBlock(11), { fills: 2, issuance: 1 });
  const v = flow.view();
  assert.equal(v.totals.trades, 2, 'block 10 and the block-less fill remain'); assert.equal(v.totals.sell_usd, 0); assert.equal(v.totals.mints, 1);
  assert.deepEqual(flow.dropFromBlock('nope'), { fills: 0, issuance: 0 });
  // the reorged block can be ingested again without being blocked by a stale key
  flow.ingestFills([fill('b11', { block: 11, side: 'sell', usd: 40 })], symbolFor);
  assert.equal(flow.view().totals.sell_usd, 40);
}

// 11. eviction: in-order arrival never sorts; out-of-order arrival sorts rarely and evicts the true oldest
{
  const originalSort = Array.prototype.sort; let sorts = 0;
  Array.prototype.sort = function (...args) { sorts++; return originalSort.apply(this, args); };
  try {
    const flow = fresh({ maxFills: 1000, maxAgeSeconds: 10 ** 9 });
    for (let i = 0; i < 5000; i++) flow.ingestFills([fill('in' + i, { ts: clock - 5000 + i / 2 })], symbolFor);
    assert.equal(sorts, 0, 'in-order ingest at the cap evicts from the front without sorting');
    assert.equal(flow.size().fills, 1000);
    sorts = 0;
    const jitter = fresh({ maxFills: 1000, maxAgeSeconds: 10 ** 9 });
    for (let i = 0; i < 5000; i++) jitter.ingestFills([fill('j' + i, { ts: clock - 5000 + i / 2 - (i % 7 === 0 ? 9 : 0) })], symbolFor);
    assert.ok(sorts <= 5000 / 50 + 5, `out-of-order ingest re-sorts in batches, not per row (${sorts} sorts)`);
    assert.ok(jitter.size().fills <= 1000);
    const kept = jitter.view(clock, { maxAgeSeconds: 10 ** 9 }).window;
    assert.ok(kept.from >= clock - 5000 + 3900 / 2 - 9, 'the oldest rows were the ones evicted');
  } finally { Array.prototype.sort = originalSort; }
  const window = createRollingWindow({ maxAgeSeconds: 100, maxSize: 3 });
  for (const [k, ts] of [['a', 10], ['b', 30], ['c', 20], ['d', 40]]) window.set(k, { ts });
  window.prune(50);
  assert.deepEqual([...window.values()].map(r => r.ts), [20, 30, 40], 'out-of-order rows are ordered before the cap evicts');
  window.prune(125);
  assert.deepEqual([...window.values()].map(r => r.ts), [30, 40], 'age eviction after re-ordering');
}
console.log('stock flow evidence: verified-only headline and rankings, unverified legs apart, event-time issuance pricing, tx+logIndex dedupe, reorg drop and amortised eviction passed');
