import assert from 'node:assert/strict';
import { checkData, normalizeDataset } from '../research/common-engine.mjs';

const iso = seconds => new Date(seconds * 1000).toISOString();
const decision = 1_577_836_800, horizon = decision + 86_400;
const row = {
  symbol: 'NVDA', decision_at: iso(decision),
  factors: { x: { value: 1, available_at: iso(decision), source: 'observed' } },
  outcome: { return_pct: 2, benchmark_return_pct: 1, horizon_end: iso(horizon), observed_at: iso(horizon + 10), benchmark_observed_at: iso(horizon + 20) },
};
const coverage = value => checkData(normalizeDataset('thelma', { decisions: [value] }), [{ id: 'x' }], horizon + 100).coverage;
assert.equal(coverage(row).outcome_eligible, 1, 'matched observations received after the horizon are eligible');
for (const field of ['observed_at', 'benchmark_observed_at']) {
  const early = structuredClone(row);
  early.outcome[field] = iso(horizon - 1);
  assert.equal(coverage(early).outcome_eligible, 0, `${field} cannot precede the outcome horizon`);
}
