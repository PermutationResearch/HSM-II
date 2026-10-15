import assert from 'node:assert/strict';
import { buildTraderAccounting } from '../trader-accounting.mjs';

const wallet = '0x1111111111111111111111111111111111111111';
const token = '0x2222222222222222222222222222222222222222';
const fill = (index, side, raw, usd, extra = {}) => ({
  id: `tx${index}:0:${token}:${side}`, tx: `tx${index}`, block: index,
  log_index: 0, ts: index * 10, wallet, token, symbol: 'ABC', handle: 'observed',
  side, amount_raw: String(raw), usd, origin: 'live-rpc', decoder_version: 3,
  wallet_source: 'tx-sender', wallet_settlement_verified: true, pool_verified: true, canonicality: 'finalized', ...extra,
});
const buy = fill(1, 'buy', 100, 100);
const sale = fill(2, 'sell', 40, 60);

const partial = buildTraderAccounting([sale, buy, sale]);
assert.equal(partial.closed.length, 1, 'Duplicate observations cannot multiply sale P/L');
assert.equal(partial.closed[0].cost_sold, 40);
assert.equal(partial.closed[0].pnl_usd, 20, 'Partial FIFO sale uses proportional observed cost');
assert.equal(partial.positions[0].amount_raw, '60');
assert.equal(partial.positions[0].cost_usd, 60);
assert.equal(partial.traders[0].net_pnl, null, 'Trade matches do not establish wallet net returns');
assert.equal(partial.coverage.economics_complete, false);

const fifo = buildTraderAccounting([buy, fill(2, 'buy', 100, 200), fill(3, 'sell', 150, 375)]);
assert.equal(fifo.closed[0].cost_sold, 200, 'FIFO spans multiple distinct purchase prices');
assert.equal(fifo.closed[0].pnl_usd, 175);
assert.equal(fifo.positions[0].cost_usd, 100);

const unknown = buildTraderAccounting([buy, fill(2, 'sell', 150, 300)]);
assert.equal(unknown.closed[0].pnl_usd, null, 'A sale exceeding observed inventory has unknown total cost');
assert.equal(unknown.closed[0].unmatched_amount_raw, '50');
assert.equal(unknown.closed[0].matched_pnl_usd, 100, 'Known matched portion remains separately qualified');
assert.equal(unknown.traders[0].realized_pnl, null);

const unpriced = buildTraderAccounting([fill(1, 'buy', 100, null), sale]);
assert.equal(unpriced.closed[0].pnl_usd, null, 'Unknown purchase price cannot create a zero-cost gain');
assert.equal(unpriced.positions[0].cost_usd, null);
assert.equal(unpriced.overview.volume, null, 'Unpriced activity makes full observed volume unavailable');
assert.equal(unpriced.overview.known_volume, 60, 'The explicitly known priced subset remains available separately');
assert.equal(unpriced.traders[0].volume, null, 'Trader volume must not imply complete pricing');
assert.equal(buildTraderAccounting([buy, { ...sale, usd: null }]).closed[0].pnl_usd, null);

const huge = 10n ** 30n;
const exact = buildTraderAccounting([fill(1, 'buy', huge + 1n, 100), fill(2, 'sell', huge, 120)]);
assert.equal(exact.positions[0].amount_raw, '1', 'Exact units preserve balances beyond Number precision');

for (const patch of [{ wallet_source: 'tx-principal' }, { wallet_source: 'leg-counterparty' },
  { wallet_settlement_verified: false }, { pool_verified: false }, { origin: 'fixture' }, { canonicality: 'unconfirmed' }, { amount_raw: null }]) {
  const result = buildTraderAccounting([{ ...buy, ...patch }, sale]);
  assert.equal(result.closed[0].pnl_usd, null, `Excluded evidence cannot seed lots: ${JSON.stringify(patch)}`);
  assert.equal(result.coverage.excluded_fills, 1);
}

const interrupted = buildTraderAccounting([buy, fill(2, 'sell', 50, 60, { pool_verified: false }), fill(3, 'sell', 50, 100)]);
assert.equal(interrupted.closed[0].pnl_usd, null, 'Excluded intervening activity invalidates the earlier inventory basis');

const routes = buildTraderAccounting([buy, fill(2, 'buy', 10, 10, { tx: 'route' }), fill(2, 'sell', 10, 11, { tx: 'route', log_index: 1 }), fill(3, 'sell', 100, 150)]);
assert.equal(routes.coverage.exclusions.routed_transaction, 2, 'Unverified router settlement cannot be attributed to sender inventory');
assert.equal(routes.closed[0].pnl_usd, null);
const cutRoute = buildTraderAccounting([fill(1, 'buy', 10, 10, { tx: 'route' }), fill(2, 'sell', 10, 11, { tx: 'route', log_index: 1 })], { maxFills: 1 });
assert.equal(cutRoute.coverage.accepted_fills, 0, 'A history cap cannot turn a known multi-leg route into a single verified trade');
assert.doesNotThrow(() => buildTraderAccounting([{ ...buy, wallet: 42 }]), 'Malformed identities must be excluded without crashing the report');

const reverted = buildTraderAccounting([buy, { ...sale, canonicality: 'orphaned' }]);
assert.equal(reverted.closed.length, 0, 'Rebuilding without canonical sale removes its realized result');
assert.equal(reverted.positions[0].amount_raw, '100', 'Orphaned events do not consume canonical inventory');

const empty = buildTraderAccounting([]);
assert.equal(empty.overview.realized_pnl, null, 'No evidence is unavailable, not zero return');
assert.equal(empty.overview.win_rate, null);
assert.equal(buildTraderAccounting([buy, sale], { maxFills: 1 }).coverage.truncated, true);
assert.equal(buildTraderAccounting([buy, sale], { maxFills: 1 }).closed[0].pnl_usd, null, 'Truncation cannot fabricate prior inventory');
assert.doesNotThrow(() => JSON.stringify(fifo), 'Exact units must serialize for API/storage');
console.log('trader accounting: FIFO, missing cost/prices, exact units, provenance, routes, deduplication, reorg rebuild and bounded history passed');
