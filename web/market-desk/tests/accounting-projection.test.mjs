import assert from 'node:assert/strict';
import { createAccountingProjection } from '../accounting-projection.mjs';
import { buildTraderAccounting } from '../trader-accounting.mjs';
import { canonicality } from '../finality.mjs';

const wallet = '0x' + '1'.repeat(40), token = '0x' + '2'.repeat(40);
const fill = (block, side, usd, ts = 1000) => ({
  id: `tx${block}:0`, tx: `tx${block}`, block, log_index: 0, ts,
  wallet, token, symbol: 'ABC', side, amount_raw: '100', usd,
  origin: 'live-rpc', wallet_source: 'tx-sender', pool_verified: true,
  wallet_settlement_verified: true, canonicality: 'unconfirmed',
});
const rows = new Map([[1, fill(10, 'buy', 100)], [2, fill(20, 'sell', 120, 1001)]]);
const watermarks = (safe, finalized = null) => ({ safe: safe === null ? null : { number: safe }, finalized: finalized === null ? null : { number: finalized } });
const projection = createAccountingProjection();
let revision = 1;
const read = (safe = 15, now = 1100, extra = {}) => projection.read({ fills: rows.values(), revision, watermarks: watermarks(safe), now, maxFills: 50000, ...extra });
const first = read();
assert.equal(first.coverage.accepted_fills, 1);
assert.deepEqual(first.overview.last_5m, { buys: 1, sells: 0, volume: 100 });
const tick = read(16, 1101);
assert.equal(tick.traders, first.traders, 'clock seconds and advancing heads below the next pending fill reuse historical accounting');
assert.equal(tick.positions, first.positions);
const confirmed = read(20);
assert.equal(confirmed.closed[0].pnl_usd, 20, 'crossing a pending fill block admits its sale');
const finalized = read(21, 1101, { watermarks: watermarks(21, 20) });
assert.equal(finalized.closed[0].canonicality, 'finalized', 'finality labels remain current');
assert.equal(finalized.overview.biggest_buy.canonicality, 'finalized');
assert.equal(rows.get(1).canonicality, 'unconfirmed', 'projection never mutates source evidence');
const beforeExpiry = read(21, 1300, { watermarks: watermarks(21, 20) });
assert.deepEqual(beforeExpiry.overview.last_5m, { buys: 1, sells: 1, volume: 220 }, 'exactly five minutes old remains included');
const expired = read(21, 1301, { watermarks: watermarks(21, 20) });
assert.equal(expired.traders, beforeExpiry.traders, 'recent-window expiration cannot replay FIFO');
assert.deepEqual(expired.overview.last_5m, { buys: 0, sells: 1, volume: 120 });
assert.deepEqual(read(21, 1302, { watermarks: watermarks(21, 20) }).overview.last_5m, { buys: 0, sells: 0, volume: 0 });
assert.deepEqual(read(21, 1100, { watermarks: watermarks(21, 20) }).overview.last_5m, { buys: 1, sells: 1, volume: 220 }, 'clock rollback restores time-window membership');
assert.equal(read(15).coverage.accepted_fills, 1, 'confirmation retreat removes the sale');
assert.equal(read(null).coverage.accepted_fills, 0, 'loss of finality removes confirmations');
assert.equal(read(20).closed.length, 1);
rows.delete(2); revision++;
assert.equal(read(20).closed.length, 0, 'revision invalidates a removed sale');
assert.equal(read(20).positions[0].amount_raw, '100');
rows.set(2, fill(20, 'sell', null)); revision++;
assert.equal(read(20).overview.last_5m.volume, null, 'unknown recent prices never become zero');
const truncated = read(20, 1100, { maxFills: 1 });
assert.equal(truncated.coverage.truncated, true, 'retention configuration changes rebuild historical accounting');
assert.equal(truncated.coverage.retained_limit, 1);
assert.equal(truncated.closed[0].cost_sold, null);
rows.clear(); revision++;
assert.equal(read().coverage.retained_fills, 0, 'empty revisions clear old accounting');
assert.equal(read().schema, 'trader-accounting/v1');
assert.equal(read().coverage.observation_window_limited, true);

const stable = createAccountingProjection();
const stableRows = [fill(10, 'buy', 100), fill(20, 'sell', 120, 1001)];
for (let tick = 0; tick < 100; tick++) {
  const result = stable.read({ fills: stableRows.values(), revision: 1, watermarks: watermarks(20 + tick, 0), now: 1100 + tick });
  assert.equal(result.closed[0].pnl_usd, 20);
}
assert.deepEqual(stable.stats(), { historical_builds: 1, window_builds: 1 }, '100 polling reads with no evidence or membership change build accounting once');
const labelUpgrade = stable.read({ fills: stableRows.values(), revision: 1, watermarks: watermarks(120, 20), now: 1200 });
assert.equal(labelUpgrade.closed[0].canonicality, 'finalized');
assert.equal(stable.stats().historical_builds, 1, 'safe-to-finalized label upgrade does not replay FIFO');

// Compare the full public payload with the original uncached algorithm across
// pending confirmations, expiry, a retreat and unavailable finality.
const equivalent = createAccountingProjection();
for (const [marks, now] of [[watermarks(15, 0), 1100], [watermarks(20, 0), 1101], [watermarks(21, 20), 1301], [watermarks(15, 0), 1302], [null, 1100]]) {
  const projected = stableRows.map(row => ({ ...row, canonicality: marks ? canonicality(row.block, marks) : row.canonicality }));
  const expected = buildTraderAccounting(projected, { maxFills: 50000, historyComplete: false });
  expected.schema = 'trader-accounting/v1';
  expected.coverage.retained_limit = 50000;
  expected.coverage.observation_window_limited = true;
  const recent = projected.filter(row => row.ts >= now - 300 && row.pool_verified && row.wallet_settlement_verified && ['safe', 'finalized'].includes(row.canonicality));
  expected.overview.last_5m = { buys: recent.filter(row => row.side === 'buy').length, sells: recent.filter(row => row.side === 'sell').length, volume: recent.some(row => !Number.isFinite(row.usd)) ? null : recent.reduce((sum, row) => sum + row.usd, 0) };
  assert.deepEqual(equivalent.read({ fills: stableRows.values(), revision: 1, watermarks: marks, now }), expected);
}
console.log('accounting projection: reusable FIFO, confirmation changes, removal, price uncertainty and independent window expiry passed');
