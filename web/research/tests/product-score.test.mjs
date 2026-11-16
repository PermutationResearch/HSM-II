import test from 'node:test';
import assert from 'node:assert/strict';
import { gradeProductRun, scorecards, scorecardRanges, repeatReliability, repeatControls, turnTokens, validateProductCases } from '../learning/product-score.mjs';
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

test('reviewed coverage means accept three-decimal rounding and reject materially different means', () => {
  for (const [product, count, mean, rounded, wrong] of [
    ['trenches', 119, -1.1940792722442937, '-1.194', '-1.184'],
    ['thelma', 208, -1.7821990384615403, '-1.782', '-1.772'],
  ]) {
    const c = {...kase(product), expected: [{label: 'observations', value: count}, {label: 'mean outcome', value: mean}]};
    const run = value => [{type: 'evidence', name: 'research_workspace', data: {snapshot: {id: snap}, coverage: {input: count}, label_baseline: {mean}}},
      {type: 'answer', text: `${count} observations. Mean outcome: ${value} percent.`}];
    assert.equal(gradeProductRun(c, run(rounded)).pass, true, product + ': correctly rounded');
    assert.equal(gradeProductRun(c, run(wrong)).pass, false, product + ': materially wrong');
  }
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

test('correct-looking figures cannot pass a turn whose final receipt says failed or cancelled', () => {
  for (const state of ['failed', 'cancelled', 'interrupted', 'unknown']) {
    assert.equal(gradeProductRun(kase(), events(), {...trace, lifecycle: {state}}).pass, false, state);
  }
  assert.equal(gradeProductRun(kase(), events(), {...trace, lifecycle: {state: 'finished'}}).pass, true);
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

test('pass^k requires every attempt, so one successful retry cannot hide a flaky case', () => {
  const stable = kase(), flaky = {...kase(), id: 'flaky'}, run = (c, pass) => ({...c, pass});
  const card = repeatReliability([stable, flaky], [[run(flaky, true), run(stable, true)], [run(stable, true), run(flaky, false)], [run(flaky, true), run(stable, true)]]).thelma;
  assert.deepEqual([card.k, card.every_time, card.any_time, card.pass_k], [3, 1, 2, 0.5]);
  assert.deepEqual(card.results.find(r => r.id === flaky.id).attempts, ['pass', 'fail', 'pass']);
});

test('unavailable, missing, and duplicated attempts cannot improve every-time reliability', () => {
  const c = kase(), ok = {...c, pass: true};
  const card = repeatReliability([c], [[ok], [{...ok, void: true}], [], [ok, ok]]).thelma;
  assert.deepEqual(card.results[0].attempts, ['pass', 'void', 'missing', 'duplicate']);
  assert.deepEqual([card.pass_k, card.any_time, card.unavailable_attempts], [0, 1, 3]);
});

test('every-time reliability matches pinned identities and keeps products separate', () => {
  const trenches = kase('trenches'), pinechart = kase('pinechart');
  const cards = repeatReliability([trenches, pinechart], [[{...pinechart, pass: true}, {...trenches, pass: true}], [{...trenches, snapshot_id: other, pass: true}, {...pinechart, pass: true}]]);
  assert.deepEqual([cards.trenches.pass_k, cards.pinechart.pass_k, cards.thelma.pass_k], [0, 1, null]);
  assert.deepEqual(cards.trenches.results[0].attempts, ['pass', 'missing']);
  assert.deepEqual(Object.keys(cards), ['trenches', 'pinechart', 'thelma']);
});

test('empty case sets and zero attempts remain ungraded rather than passing vacuously', () => {
  assert.equal(repeatReliability([], [[], [], []]).thelma.pass_k, null);
  const card = repeatReliability([kase()], []).thelma;
  assert.deepEqual([card.pass_k, card.every_time, card.any_time], [null, 0, 0]);
});

test('within-arm control checks record the actual main model, runtime source and policy', () => {
  const a = {step_models: [{provider: 'fixture', model: 'model-a'}], model_metadata_missing: false, code: {tree_sha256: 'runtime-a', host: {tree_sha256: 'host-a'}, settings: {turn_budget_ms: 60000}}, policy: {groups: 'policy-a'}, lifecycle: {state: 'finished'}};
  assert.equal(repeatControls([[a], [a], [a]]).consistent, true);
  const changedModel = {...a, step_models: [{provider: 'fixture', model: 'model-b'}]};
  assert.deepEqual(repeatControls([[a], [changedModel]]).reasons, ['main model or provider changed']);
  const changedHarness = {...a, code: {...a.code, tree_sha256: 'runtime-b'}, policy: {groups: 'policy-b'}};
  assert.deepEqual(repeatControls([[a], [changedHarness]]).reasons, ['runtime code changed within the arm', 'policy versions changed within the arm']);
  assert.equal(repeatControls([[{...a, step_models: [], model_metadata_missing: true}]]).consistent, false);
  assert.equal(repeatControls([]).consistent, false, 'unknown identity is not a fixed-model experiment');
});

test('host-only context/tool edits and changed budgets invalidate otherwise identical repeats', () => {
  const a = {step_models: [{provider: 'fixture', model: 'model-a'}], model_metadata_missing: false,
    code: {tree_sha256: 'package-a', host: {tree_sha256: 'host-a'}, settings: {turn_budget_ms: 60000}}, policy: {groups: 'policy-a'}, lifecycle: {state: 'finished'}};
  assert.equal(repeatControls([[a], [a], [a]]).consistent, true);
  const hostChanged = {...a, code: {...a.code, host: {tree_sha256: 'host-b'}}};
  assert.equal(repeatControls([[a], [hostChanged]]).consistent, false, 'the package hash alone cannot certify the host context builder');
  const budgetChanged = {...a, code: {...a.code, settings: {turn_budget_ms: 120000}}};
  assert.equal(repeatControls([[a], [budgetChanged]]).consistent, false, 'a changed budget is a second experimental variable');
});

test('owner-approved whole workspace zoom uses the exact product, snapshot, cutoff and feature specs',()=>{
 const c={...kase(),evaluated_at:1234567890,features:[{id:'x'}]},value=events()[1].data;
 const result={kind:'evidence_zoom',tool:'research_workspace',path:'',args:{product:c.product,snapshot_id:c.snapshot_id,request_json:JSON.stringify({evaluated_at:c.evaluated_at,features:c.features})},value:{...value,product:c.product}};
 const run=data=>[{type:'evidence',name:'zoom_evidence',data},{type:'answer',text:events().at(-1).text}];
 assert.equal(gradeProductRun(c,run(result),trace).pass,true);
 for(const change of [r=>{r.value.product='trenches'},r=>{r.value.snapshot.id=other},r=>{r.path='label_baseline'},r=>{r.tool='run_code'},r=>{const q=JSON.parse(r.args.request_json);q.evaluated_at--;r.args.request_json=JSON.stringify(q)},r=>{const q=JSON.parse(r.args.request_json);q.features=[];r.args.request_json=JSON.stringify(q)}]){
  const wrong=structuredClone(result);change(wrong);assert.equal(gradeProductRun(c,run(wrong),trace).pinned,false);
 }
 const invented=run(result);invented.at(-1).text+=' Unsupported result 87.5%.';assert.equal(gradeProductRun(c,invented,trace).pass,false,'the correction does not exempt any financial figure');
});
