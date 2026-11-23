// Block trades fit the model's output budget (2026-11-09): a busy day's tape (60 three-leg blocks and 40 large trades)
// comes back under SHAPE_BUDGET by default, newest blocks and largest trades first, with the totals over every block
// and the counts shown; legs carry only what the card draws; an explicit limit is honoured even past the budget.
import test from 'node:test';
import assert from 'node:assert/strict';
import { thalexTools } from '../research/thalex-options.mjs';
import { SHAPE_BUDGET } from '../../research/core/output-shape.mjs';
import { market, NOW } from './thalex-fixture.mjs';

const T0 = NOW - 6 * 3600_000;
const trades = [];
for (let b = 0; b < 60; b++) for (const [k, cp, dir] of [[90000, 'P', 'buy'], [95000, 'P', 'sell'], [110000, 'C', 'buy']])
  trades.push({ trade_id: `b${b}${k}`, timestamp: T0 + b * 60_000, instrument_name: `BTC-27NOV26-${k}-${cp}`, direction: dir, amount: 25 + b, price: 0.01, index_price: 100_000, iv: 50, block_trade_id: `BLOCK-${b}`, block_trade_leg_count: 3, combo_id: null });
for (let i = 0; i < 40; i++) trades.push({ trade_id: `l${i}`, timestamp: T0 + i * 30_000, instrument_name: 'BTC-27NOV26-100000-C', direction: 'buy', amount: 10 + i, price: 0.02, index_price: 100_000, iv: 48 });
const deribit = { trades: async () => ({ trades: [...trades].sort((a, b) => b.timestamp - a.timestamp), complete: true }) };
const blocks = () => thalexTools(market(), { now: () => NOW, deribit }).find(t => t.name === 'options_block_trades').handler;

test('by default a busy tape fits the budget: newest blocks and largest trades first, totals over everything', async () => {
  const r = await blocks()({ underlying: 'BTC' });
  assert.ok(JSON.stringify(r).length <= SHAPE_BUDGET, `${JSON.stringify(r).length} characters`);
  assert.equal(r.block_count, 60, 'the count covers every block, not only those shown');
  assert.equal(r.block_notional_usd, 60 * 3 * 100_000 * 25 + 3 * 100_000 * (59 * 60 / 2), 'notional sums all 60 blocks');
  assert.equal(r.blocks_shown, r.blocks.length);
  assert.ok(r.blocks.length >= 3 && r.blocks.length < 60);
  assert.equal(r.blocks[0].id, 'BLOCK-59', 'newest block first');
  assert.equal(r.large_trade_count, 40);
  assert.ok(r.large_trades.length >= 1 && r.large_trades[0].amount === 49, 'largest single trade first');
  assert.deepEqual(Object.keys(r.blocks[0].legs[0]), ['instrument', 'direction', 'amount', 'expiry_code', 'strike', 'type', 'price_usd', 'iv_pct'], 'legs carry what the card draws');
});

test('an explicit limit is honoured even past the budget', async () => {
  const r = await blocks()({ underlying: 'BTC', limit: 40 });
  assert.equal(r.blocks.length, 40);
  assert.equal(r.blocks_shown, 40);
  assert.equal(r.large_trades.length, 10, 'large trades stay capped at ten, what the card lists');
  assert.ok(JSON.stringify(r).length > SHAPE_BUDGET);
});
