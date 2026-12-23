// The model reads the shape, not the byte count (2026-11-11): a payload whose rows the engine draws becomes a digest
// with counts and endpoints even when it fits the character budget. Scalars and small lists stay whole.
import test from 'node:test';
import assert from 'node:assert/strict';
import { seriesHeavy, shapeForModel } from '../core/output-shape.mjs';

test('series rows are digested under the character budget; scalars and small lists stay whole', () => {
  const payload = {
    kind: 'options_payoff', index: 73709.83, breakevens: [73947.13],
    curves: { at_expiry: Array.from({ length: 100 }, (_, i) => [60000 + i, i]) },
  };
  assert.equal(seriesHeavy(payload), true, 'a long nested series is engine-drawn');
  assert.equal(seriesHeavy({ rows: [{ a: 1 }] }), false, 'a short table is not');
  assert.equal(seriesHeavy({ rows: Array.from({ length: 21 }, (_, i) => ({ time: 1794000000 + i, close: i })) }), true, 'timed rows are points');
  // A short table of named rows (strikes, markets, pools) is read row by row; under the budget it stays whole (2026-11-11).
  assert.equal(seriesHeavy({ rows: Array.from({ length: 25 }, (_, i) => ({ strike: 70000 + i * 1000, call_mark: 900 - i * 30 })) }), false, 'named rows are a table, not a series');

  const shaped = shapeForModel(payload, { tool: 'options_payoff', evidenceId: 'ev_0123456789abcdef' });
  assert.equal(shaped.index, 73709.83, 'scalars survive');
  assert.deepEqual(shaped.breakevens, [73947.13], 'a small list stays readable');
  assert.equal(shaped.curves.at_expiry.count, 100, 'the series is counted');
  assert.equal(shaped.curves.at_expiry.first.length, 2);
  assert.equal(shaped.evidence_id, 'ev_0123456789abcdef', 'the handle is how the model reads the rows');
  assert.equal(shaped.model_context_truncated, true);
});
