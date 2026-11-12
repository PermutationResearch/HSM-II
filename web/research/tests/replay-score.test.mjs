// A replay hit is the case's own citation (2026-11-12), not any number in the dumped answer.
import test from 'node:test';
import assert from 'node:assert/strict';
import { cited, matches } from '../eval/replay-score.mjs';

const c = { value: 17.75, tool: 'get_thelma_panel', path: 'targets.0.expected_return_pct' };

test('only the case path with its value counts', () => {
  assert.equal(cited('AAPL\'s expected return is 17.75 (get_thelma_panel: targets.0.expected_return_pct).', c), true);
  assert.equal(cited('The panel: 17.75, 29.69, 71.28 and 64.', c), false, 'a dump is not a grounded citation');
  assert.equal(cited('17.75 (get_thelma_panel: targets.0.company_score)', c), false, 'the wrong path does not count');
  assert.equal(cited('17.75 (other_tool: targets.0.expected_return_pct)', c), false, 'the wrong tool does not count');
  assert.equal(cited('17.8 (get_thelma_panel: targets.0.expected_return_pct)', c), false, 'a rounded value is not the reference');
});

test('dry-run still checks the frozen payload', () => {
  assert.equal(matches(17.75, 17.75), true);
  assert.equal(matches(64, 64), true);
  assert.equal(matches(17.8, 17.75), false);
});
