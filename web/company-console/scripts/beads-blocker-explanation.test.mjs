import test from 'node:test';
import assert from 'node:assert/strict';
import { explainBeadDependencies } from '../app/lib/beads-blocker-explanation.ts';
const node = (id, status = 'open') => ({ id, label: id, attributes: { status } });
const edge = (from, to, relation = 'blocks') => ({ from, to, relation });

test('BV direction matches ledger: from depends on to; closed anchors are satisfied', () => {
  const result = explainBeadDependencies([node('task'), node('open'), node('closed', 'closed'), node('behind-closed')], [edge('task', 'open'), edge('task', 'closed'), edge('closed', 'behind-closed')], 'task', 'bv-robot-graph');
  assert.deepEqual(result.directBlockers, ['open']);
  assert.deepEqual(result.satisfiedPrerequisites, ['closed']);
  assert.deepEqual(result.upstream, ['open']);
});

test('fallback blocks and depends_on normalize to the same dependency', () => {
  const result = explainBeadDependencies([node('task'), node('pre')], [edge('pre', 'task'), edge('task', 'pre', 'depends_on')], 'task', 'fallback');
  assert.deepEqual(result.directBlockers, ['pre']);
  assert.equal(result.cycle, false);
});

test('cycles terminate, deduplicate diamonds, and omit unrelated and finished work', () => {
  const result = explainBeadDependencies(['task', 'a', 'b', 'c', 'other'].map(id => node(id)).concat(node('done', 'closed')), [edge('task', 'a'), edge('task', 'b'), edge('a', 'c'), edge('b', 'c'), edge('c', 'task'), edge('other', 'task', 'related'), edge('done', 'task')], 'task', 'bv-robot-graph');
  assert.deepEqual(result.upstream, ['a', 'b', 'c']);
  assert.deepEqual(result.downstream, ['c', 'a', 'b']);
  assert.equal(result.cycle, true);
});

test('missing and unknown statuses stay explicit, never assumed open', () => {
  const result = explainBeadDependencies([node('task'), node('unknown', 'mystery')], [edge('task', 'missing'), edge('missing', 'unknown')], 'task', 'bv-robot-graph');
  assert.deepEqual(result.directBlockers, []);
  assert.deepEqual(result.unknownPrerequisites, ['missing', 'unknown']);
});

test('closed selected task has no unresolved downstream impact', () => {
  const result = explainBeadDependencies([node('task', 'closed'), node('dependent')], [edge('dependent', 'task')], 'task', 'bv-robot-graph');
  assert.deepEqual(result.downstream, []);
});
