import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createTurnTraces} from '../learning/turn-traces.mjs';
import {TURN_STATECHART, transitionTurn} from '../learning/turn-lifecycle.mjs';
import {runAgentTurn} from '../core/local-research-agent.mjs';
import {createEvidenceStore} from '../core/evidence-store.mjs';

test('a committed final turn cannot be rewritten by a later error or event', t => {
  const home = mkdtempSync(join(tmpdir(), 'turn-final-'));
  t.after(() => rmSync(home, {recursive: true, force: true}));
  let traces = createTurnTraces({home});
  const trace = traces.begin({question: 'Explain the retained observation.'});
  trace.observe({type: 'phase', name: 'model', ms: 2});
  trace.observe({type: 'phase', name: 'check', ms: 1, claims: {dropped: []}});
  trace.observe({type: 'answer', text: 'The observation is retained.', stop_reason: 'answered'});
  assert.equal(trace.end({answer: 'The observation is retained.'}), 'answered');
  trace.observe({type: 'model_call', ok: false, stop_reason: 'truncated'});
  assert.equal(trace.end({error: 'Late bookkeeping error'}), 'answered', 'the first final status wins');
  traces.close(); traces = createTurnTraces({home});
  try {
    const saved = traces.get(trace.id);
    assert.equal(saved.outcome, 'answered');
    assert.equal(saved.stop_reason, 'answered');
    assert.deepEqual(saved.calls, [], 'post-final events cannot change the stored record');
    assert.deepEqual(saved.lifecycle.history, ['planned', 'model_returned', 'claim_checked', 'answer_ready', 'finished']);
  } finally {traces.close();}
});

test('the actual tool loop records retained evidence, then claim checking, then a final response', async t => {
  const home = mkdtempSync(join(tmpdir(), 'turn-chart-')), evidence = createEvidenceStore({home}), traces = createTurnTraces({home, evidence});
  t.after(() => {traces.close(); evidence.close(); rmSync(home, {recursive: true, force: true});});
  const trace = traces.begin({question: 'Explain the BTC observation.'}); let calls = 0;
  const answer = await runAgentTurn({question: 'Explain the BTC observation.', toolMap: false, evidenceStore: evidence,
    tools: [{name: 'get_funding', description: 'Read the observation.', inputSchema: {type: 'object'}, handler: async () => ({note: 'Observation retained.'})}],
    modelCall: async () => calls++ ? {content: 'The observation is retained.', tool_calls: []} : {content: '', tool_calls: [{function: {name: 'get_funding', arguments: {}}}]},
    emit: event => trace.observe(event)});
  trace.end({answer});
  const {state, history} = traces.get(trace.id).lifecycle;
  assert.equal(state, 'finished');
  assert.ok(history.includes('collecting') && history.includes('evidence_retained'));
  assert.ok(history.indexOf('claim_checked') < history.indexOf('answer_ready'));
  assert.equal(history.at(-1), 'finished');
});

test('terminal states are absorbing and stop reason is independent from answer quality', t => {
  for (const state of Object.values(TURN_STATECHART.terminal)) assert.equal(transitionTurn(state, 'MODEL'), state);
  assert.throws(() => transitionTurn('planned', 'invented'), /Unknown turn transition/);
  const home = mkdtempSync(join(tmpdir(), 'turn-status-')), traces = createTurnTraces({home});
  t.after(() => {traces.close(); rmSync(home, {recursive: true, force: true});});
  for (const [stopReason, answer, error, given, state] of [
    ['answered', 'A checked response.', null, null, 'finished'],
    ['budget_exhausted', 'The checked part.', null, 'partial', 'finished'],
    ['truncated', null, 'Output truncated.', null, 'failed'],
    ['cancelled', null, 'Cancelled.', null, 'cancelled'],
    ['interrupted', null, 'Restarted.', null, 'interrupted'],
    ['blocked', 'Needs approval.', null, 'gate_escalate', 'blocked'],
    ['unknown', null, null, null, 'unknown'],
  ]) {
    const trace = traces.begin({question: 'Lifecycle fixture.'}); trace.end({answer, error, outcome: given, stopReason});
    const saved = traces.get(trace.id); assert.equal(saved.lifecycle.state, state); assert.equal(saved.stop_reason, stopReason);
    if (given) assert.equal(saved.outcome, given);
    if (!answer && !error && !given) assert.equal(saved.outcome, 'unknown', 'no response is not an answered turn');
  }
});
