// The THELMA ledger as the pipeline writes it today (2026-11-10): as_of dates, the decision's own numbers and raw
// forward returns by horizon, with no factors. The catalog showed "no metrics yet" because only the older factors
// layout was read.
import test from 'node:test';
import assert from 'node:assert/strict';
import { normalizeDataset } from '../research/common-engine.mjs';

const ledger = { version: 1, decisions: [
  { decision_id: 'p:2026-07-01:AAPL', as_of: '2026-07-01', symbol: 'AAPL', current_weight: 0.15, target_weight: 0.148, delta_weight: -0.002, predicted_return_pct: 5.79, estimated_cost_bps: 4, outcomes: { 21: { observed_on: '2026-07-22', return_pct: 11.33 }, 63: { observed_on: '2026-09-03', return_pct: 10.39 } } },
  { decision_id: 'p:2026-07-01:MSFT', as_of: '2026-07-01', symbol: 'MSFT', current_weight: 0.1, target_weight: 0.12, delta_weight: 0.02, predicted_return_pct: 1.99, estimated_cost_bps: 4, outcomes: {} },
] };

test('the current ledger layout lists its metrics and the 21-day outcome', () => {
  const d = normalizeDataset('thelma', ledger);
  assert.deepEqual(d.features.map(f => f.id), ['predicted_return_pct', 'target_weight', 'current_weight', 'delta_weight', 'estimated_cost_bps']);
  assert.equal(d.rows[0].facts.predicted_return_pct.value, 5.79);
  assert.equal(d.rows[0].at, Date.parse('2026-07-01T21:00:00Z') / 1000, 'known at the decision day\'s US close');
  assert.deepEqual([d.rows[0].outcome.value, d.rows[0].outcome.available_at], [11.33, Date.parse('2026-07-22T21:00:00Z') / 1000]);
  assert.equal(d.rows[1].outcome.value, null, 'a decision without a 21-day return has no outcome, not zero');
  assert.match(d.outcome.description, /raw return over 21 trading days/);
});
