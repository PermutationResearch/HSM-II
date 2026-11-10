import test from 'node:test';
import assert from 'node:assert/strict';
import { gradeProductRun, scorecards, scorecardRanges, turnTokens, validateProductCases } from '../learning/product-score.mjs';
import { PRODUCT_CASES } from '../eval/product-cases.mjs';

const snap = 'a'.repeat(64), other = 'b'.repeat(64);
const kase = (product = 'thelma') => ({ id: `${product}-coverage`, product, snapshot_id: snap, question: `Using research snapshot ${snap}, how many observations had an outcome known by then?`, expected: [{ label: 'outcome eligible', value: 1234 }, { label: 'mean outcome', value: 0.4213 }] });
const events = ({ id = snap, answer = 'Of 1,500 observations, 1,234 had a known outcome; the mean outcome was 0.42 percentage points.', tools = ['research_workspace'] } = {}) => [
  ...tools.map(tool => ({ type: 'tool_progress', status: 'running', tool })),
  { type: 'evidence', name: 'research_workspace', data: { coverage: { input: 1500, outcome_eligible: 1234 }, label_baseline: { mean: 0.4213 }, snapshot: { id } } },
  { type: 'answer', text: answer },
];
const trace = { code: { tree_sha256: 'x' }, calls: [{ kind: 'step', input_tokens: 9000, cached_input_tokens: 6000, cache_write_input_tokens: 3000, output_tokens: 200 }, { kind: 'repair', input_tokens: 1000, cached_input_tokens: 0, cache_write_input_tokens: 1000, output_tokens: 50 }] };

test('a run passes when it scored the pinned snapshot and states every expected figure', () => {
  const r = gradeProductRun(kase(), events(), trace);
  assert.equal(r.pass, true, JSON.stringify(r));
  assert.equal(r.tokens.input, 10000, 'every call, the repair included, counts');
  assert.equal(r.tokens.repair_input, 1000);
});

test('the same numbers from a different snapshot fail: the case is about the pinned rows', () => {
  const r = gradeProductRun(kase(), events({ id: other }), trace);
  assert.equal(r.pass, false);
  assert.equal(r.pinned, false);
});

test('a missing expected figure or a figure no tool result holds fails the run', () => {
  assert.equal(gradeProductRun(kase(), events({ answer: '1,234 had a known outcome.' }), trace).figures[1].ok, false);
  const invented = gradeProductRun(kase(), events({ answer: '1,234 had a known outcome, mean 0.42, and 87.5% would have won.' }), trace);
  assert.equal(invented.pass, false);
  assert.deepEqual(invented.unsupported, ['87.5%']);
});

test('a provider failure with no answer is void, not wrong', () => {
  const r = gradeProductRun(kase(), [{ type: 'error', text: 'usage limit' }], null);
  assert.equal(r.void, true);
  const cards = scorecards([r, gradeProductRun(kase(), events(), trace)]);
  assert.deepEqual([cards.thelma.runs, cards.thelma.void, cards.thelma.accuracy], [2, 1, 1]);
});

test('scorecards keep the three products apart and have no blended total', () => {
  const cards = scorecards([gradeProductRun(kase('thelma'), events(), trace), gradeProductRun(kase('trenches'), events({ id: other }), trace)]);
  assert.deepEqual(Object.keys(cards), ['trenches', 'pinechart', 'thelma']);
  assert.deepEqual([cards.thelma.accuracy, cards.trenches.accuracy, cards.pinechart.accuracy], [1, 0, null]);
  assert.equal(cards.thelma.input_per_correct, 10000);
  const ranges = scorecardRanges([[gradeProductRun(kase(), events(), trace)], [gradeProductRun(kase(), events({ id: other }), trace)]]);
  assert.deepEqual([ranges.thelma.accuracy.min, ranges.thelma.accuracy.max], [0, 1]);
});

test('cases must name a pinned snapshot in the question and carry engine figures', () => {
  assert.equal(validateProductCases([kase()]), 1);
  assert.throws(() => validateProductCases([{ ...kase(), question: 'How many?' }]), /must name its snapshot_id/);
  assert.throws(() => validateProductCases([{ ...kase(), product: 'all' }]), /product must be one of/);
  assert.equal(validateProductCases(PRODUCT_CASES), PRODUCT_CASES.length, 'the owner-written set is valid');
  assert.equal(turnTokens([]).input, null, 'no records is unknown, never zero');
});
