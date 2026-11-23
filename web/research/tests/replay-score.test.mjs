// A replay hit is the case's own citation (2026-11-12), not any number in the dumped answer.
import test from 'node:test';
import assert from 'node:assert/strict';
import { cited, matches } from '../eval/replay-score.mjs';
import { createNumericReferences } from '../core/grounded-numbers.mjs';

const c = { value: 17.75, tool: 'get_thelma_panel', path: 'targets.0.expected_return_pct' };

// The citation is whatever the resolver writes for the frozen payload, so the scorer and the checker cannot drift
// apart again (2026-11-18: the scorer expected "targets.0." while the resolver wrote "targets[0].").
function citation(field, payload = { targets: [{ expected_return_pct: 17.75, company_score: 17.75 }] }) {
  const numbers = createNumericReferences(), refs = numbers.add('get_thelma_panel', payload);
  return numbers.resolve(`AAPL reads ${refs.find(r => r.path === field).token}.`);
}

test('only the case path with its value counts', () => {
  assert.equal(cited(citation('targets[0].expected_return_pct'), c), true, 'the resolver\'s own citation of the case path is a hit');
  assert.equal(cited('The panel: 17.75, 29.69, 71.28 and 64.', c), false, 'a dump is not a grounded citation');
  assert.equal(cited(citation('targets[0].company_score'), c), false, 'the wrong path does not count');
  assert.equal(cited('17.75 (other_tool: targets[0].expected_return_pct)', c), false, 'the wrong tool does not count');
  assert.equal(cited('17.8 (get_thelma_panel: targets[0].expected_return_pct)', c), false, 'a rounded value is not the reference');
  assert.equal(cited(citation('targets[1].expected_return_pct', { targets: [{ expected_return_pct: 1.5 }, { expected_return_pct: 17.75 }] }), c), false, 'another row of the array does not count');
});

test('a path without an array index is cited as written', () => {
  const numbers = createNumericReferences(), refs = numbers.add('get_thelma_panel', { universe: 64 });
  assert.equal(cited(numbers.resolve(`The universe holds ${refs[0].token} names.`), { value: 64, tool: 'get_thelma_panel', path: 'universe' }), true);
});

test('dry-run still checks the frozen payload', () => {
  assert.equal(matches(17.75, 17.75), true);
  assert.equal(matches(64, 64), true);
  assert.equal(matches(17.8, 17.75), false);
});
