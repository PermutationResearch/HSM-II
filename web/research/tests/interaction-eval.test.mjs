// The interaction eval counts what it claims (2026-11-11): the static arm pays for a second model turn, the interactive
// arm reads the card's payload. No token count is invented when a provider reports none.
import test from 'node:test';
import assert from 'node:assert/strict';
import { INTERACTION_CASES, runInteractionEval } from '../eval/interaction-eval.mjs';

const modelCall = async (input, options = {}) => {
  options.onUsage?.({ input_tokens: 10, output_tokens: 2 });
  return { content: 'The card already shows that.', tool_calls: [] };
};

test('the static arm pays for the follow-up turn; the interactive arm answers from the payload', async () => {
  const report = await runInteractionEval({ cases: [INTERACTION_CASES[0]], modelCall });
  assert.equal(report.static.calls, 2, 'question and follow-up were both asked');
  assert.equal(report.interactive.calls, 1, 'the follow-up is local');
  assert.deepEqual([report.static.tokens, report.interactive.tokens], [24, 12]);
  assert.equal(report.interactive.correct, 1, 'the payload holds the mark');
  assert.equal(report.static.correct, 0, 'the scripted answer did not restate the card');
  assert.equal(report.static.tokens_per_correct, null, 'no correct static answer, no invented per-answer cost');
  assert.equal(report.interactive.tokens_per_correct, 12);
});

test('every case names a value the payload actually holds', async () => {
  const at = (value, path) => String(path).split('.').filter(Boolean).reduce((here, key) => here == null ? undefined : here[/^\d+$/.test(key) ? Number(key) : key], value);
  for (const k of INTERACTION_CASES) {
    const found = at(k.payload, k.path);
    assert.equal(found, k.value, `${k.id}: ${k.path} is ${found}, not ${k.value}`);
  }
  assert.equal(INTERACTION_CASES.length, 20);
});

test('a provider error voids the case instead of aborting the eval', async () => {
  const modelCall = async () => { throw Error('You have hit your usage limit.'); };
  const report = await runInteractionEval({ cases: [INTERACTION_CASES[0]], modelCall });
  assert.equal(report.cases, 1);
  assert.equal(report.void, 1);
  assert.match(report.void_cases[0].error, /usage limit/);
  assert.equal(report.static.tokens, 0, 'a voided case contributes no measured tokens');
});
