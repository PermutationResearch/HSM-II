import test from 'node:test';
import assert from 'node:assert/strict';
import { answeredScore, caseSetSha256, compareArms, summarizeRuns } from '../learning/eval-report.mjs';

const row = (id, ok, { error = null, input = 1000 } = {}) => ({ id, tool_ok: ok, group_ok: ok, error, tokens: { input } });
const run = rows => ({ rows, tokens: { input: rows.reduce((t, r) => t + r.tokens.input, 0) } });
const envelope = { provider: 'claude', models: ['m'], efforts: ['medium'], cli_version: '1', concurrency: 2, case_set_sha256: 'x', critic_sha256: 'y' };
const arm = (accuracies, extra = {}) => ({ envelope: { ...envelope, ...extra }, repeats: summarizeRuns(accuracies.map(a => run(Array.from({ length: 10 }, (_, i) => row(`c${i}`, i < a * 10))))) });

test('a failed route is void, not a wrong pick', () => {
  // The 2026-11-10 codex2 run: 8 usage-limit errors were scored as 8 misses (0.867 raw).
  const rows = [...Array.from({ length: 65 }, (_, i) => row(`ok${i}`, true)), row('miss1', false), row('miss2', false), ...Array.from({ length: 8 }, (_, i) => row(`void${i}`, false, { error: 'usage limit' }))];
  const s = answeredScore({ rows });
  assert.equal(s.void, 8, 'errored rows are counted as void');
  assert.equal(s.routed, 67);
  assert.equal(s.tool_accuracy, 0.97, 'accuracy is over routed rows only');
  assert.deepEqual(s.void_cases.slice(0, 2), ['void0', 'void1']);
});

test('repeats report the range and the cases whose verdict flipped, ignoring void rows', () => {
  const s = summarizeRuns([run([row('a', true), row('b', true), row('c', false)]), run([row('a', true), row('b', false), row('c', false, { error: 'quota' })])]);
  assert.deepEqual([s.tool_accuracy.min, s.tool_accuracy.max], [0.5, 0.667]);
  assert.deepEqual(s.flipped, [{ id: 'b', passed: 1, of: 2 }], 'c failed once by error, so it did not flip');
  assert.deepEqual(s.void, [0, 1]);
});

test('arms whose envelopes differ are not compared', () => {
  const r = compareArms(arm([0.9, 0.9, 0.9]), arm([0.9, 0.9, 0.9], { models: ['other'] }));
  assert.equal(r.comparable, false);
  assert.deepEqual(r.differs, ['models']);
});

test('fewer than three runs per arm gives no verdict', () => {
  assert.match(compareArms(arm([0.9, 0.9]), arm([0.5, 0.5])).verdict, /^no verdict/);
});

test('a gap inside the arms\' run-to-run range is within noise; a separated one is not', () => {
  assert.match(compareArms(arm([0.9, 0.8, 0.9]), arm([0.8, 0.8, 0.9])).verdict, /^accuracy within noise/);
  assert.match(compareArms(arm([0.9, 0.9, 1]), arm([0.6, 0.7, 0.7])).verdict, /^accuracy differs beyond/);
});

test('the case-set hash changes when a case accepts another tool', () => {
  const k = [{ id: 'a', question: 'q', groups: ['g'], tools: ['t'] }];
  assert.notEqual(caseSetSha256(k), caseSetSha256([{ ...k[0], tools: ['t', 'u'] }]));
  assert.equal(caseSetSha256(k), caseSetSha256([{ tools: ['t'], groups: ['g'], question: 'q', id: 'a' }]), 'key order does not matter');
});

test('the case-set hash includes negative-control behavior', () => {
  const k = [{ id: 'a', question: 'q', groups: ['g'], tools: ['t'] }];
  assert.notEqual(caseSetSha256(k), caseSetSha256([{ ...k[0], forbidden_tools: ['u'] }]));
  assert.notEqual(caseSetSha256(k), caseSetSha256([{ ...k[0], expect_no_tool: true }]));
  assert.equal(caseSetSha256(k), caseSetSha256([{ ...k[0], forbidden_tools: [], expect_no_tool: false }]));
});
