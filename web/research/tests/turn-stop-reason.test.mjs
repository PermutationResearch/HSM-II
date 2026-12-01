import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {DatabaseSync} from 'node:sqlite';
import {runAgentTurn} from '../core/local-research-agent.mjs';
import {fromAnthropic, createProviders} from '../models/providers.mjs';
import {meterModelCall} from '../latency/model-calls.mjs';
import {createTurnBudget} from '../latency/turn-budget.mjs';
import {createTurnTraces} from '../learning/turn-traces.mjs';

function harness(t) {
  const home = mkdtempSync(join(tmpdir(), 'research-stop-'));
  let traces = createTurnTraces({home});
  t.after(() => {traces.close(); rmSync(home, {recursive: true, force: true});});
  return {home, get traces() {return traces;}, reopen() {traces.close(); traces = createTurnTraces({home});}};
}
const lookup = n => ({content: '', tool_calls: [{function: {name: 'fixture', arguments: {n}}}]});
const tools = [{name: 'fixture', inputSchema: {type: 'object'}, handler: async () => ({kind: 'fixture', note: 'Retained observation.'})}];

for (const limited of [false, true]) {
  test(`scripted turn persists ${limited ? 'step-budget exhaustion' : 'natural completion'} after reopening`, async t => {
    const h = harness(t), trace = h.traces.begin({question: 'Explain the observations.'}), events = [];
    let calls = 0;
    const answer = await runAgentTurn({question: 'Explain the observations.', tools, toolMap: false,
      modelCall: async input => limited && input.tools.length ? lookup(calls++) : {content: 'The available observations are summarized.', tool_calls: []},
      emit: event => {events.push(event); trace.observe(event);}});
    assert.equal(trace.end({answer}), 'answered', 'answer quality and stop reason are separate');
    const expected = limited ? 'budget_exhausted' : 'answered';
    assert.equal(events.find(e => e.type === 'answer').stop_reason, expected);
    if (limited) assert.equal(calls, 5, 'five collection steps, then the answer-only step');
    h.reopen();
    assert.equal(h.traces.get(trace.id).stop_reason, expected);
  });
}

test('time-budget forcing is retained even when the model returns a checked answer', async t => {
  const h = harness(t), trace = h.traces.begin({question: 'Explain the observations.'});
  let clock = 0;
  const budget = createTurnBudget({ms: 1000, now: () => clock});
  const metered = meterModelCall(async input => input.tools.length ? lookup(1) : {content: 'The available observation is summarized.', tool_calls: []}, {record: event => trace.observe(event)});
  const answer = await runAgentTurn({question: 'Explain the observations.', tools, toolMap: false,
    modelCall: budget.wrap(metered), onTool: () => {budget.gathered(); clock = 2000;}, emit: event => trace.observe(event)});
  trace.end({answer}); h.reopen();
  assert.equal(h.traces.get(trace.id).stop_reason, 'budget_exhausted');
});

for (const provider of ['anthropic', 'openai', 'gpt', 'ollama']) {
  test(`${provider}: reported output truncation cannot become a finished answer or tool call`, async t => {
    const h = harness(t), trace = h.traces.begin({question: 'Explain the observations.'});
    let call;
    if (provider === 'anthropic') call = async () => fromAnthropic({stop_reason: 'max_tokens', content: [{type: 'text', text: 'Unfinished answer.'}, {type: 'tool_use', name: 'fixture', input: {}}]});
    else {
      const message = {content: 'Unfinished answer.', tool_calls: [{function: {name: 'fixture', arguments: '{}'}}]};
      const body = provider === 'openai'
        ? {choices: [{finish_reason: 'length', message}]}
        : provider === 'gpt'
          ? {status: 'incomplete', incomplete_details: {reason: 'max_output_tokens'}, output: [{type: 'message', content: [{type: 'output_text', text: 'Unfinished answer.'}]}, {type: 'function_call', call_id: 'c', name: 'fixture', arguments: '{}'}]}
          : {done_reason: 'length', message};
      const providers = createProviders({env: {RESEARCH_OPENAI_BASE_URL: 'http://fixture.invalid', RESEARCH_OPENAI_MODEL: 'fixture', RESEARCH_OLLAMA_MODEL: 'fixture', OPENAI_API_KEY: 'fixture'},
        fetchImpl: async () => ({ok: true, json: async () => body})});
      call = providers.calls[provider];
    }
    const metered = meterModelCall(call, {record: event => trace.observe(event)});
    let toolCalls = 0; const emitted = [];
    await assert.rejects(runAgentTurn({question: 'Explain the observations.', tools: [{...tools[0], handler: async () => {toolCalls++; return {};}}], toolMap: false,
      modelCall: metered, emit: event => {emitted.push(event); trace.observe(event);}}), error => error.code === 'MODEL_OUTPUT_TRUNCATED');
    assert.equal(toolCalls, 0, 'a tool request in a truncated provider reply is not executed');
    assert.ok(!emitted.some(event => event.type === 'answer'));
    trace.end({error: 'provider stopped before completion'}); h.reopen();
    assert.equal(h.traces.get(trace.id).stop_reason, 'truncated');
    assert.equal(h.traces.get(trace.id).outcome, 'error');
  });
}

test('old completed traces keep unknown reasons, unfinished traces remain interrupted, and gates are blocked', t => {
  const h = harness(t), old = h.traces.begin({question: 'Old completed trace.'}), interrupted = h.traces.begin({question: 'Interrupted trace.'});
  old.end({answer: 'An older answer.'});
  const db = new DatabaseSync(join(h.home, 'traces.sqlite'));
  db.prepare('UPDATE turn_traces SET stop_reason=NULL WHERE id=?').run(old.id); db.close();
  const blocked = h.traces.begin({question: 'A question needing clarification.'}); blocked.end({answer: 'Which source?', outcome: 'gate_clarify'});
  h.reopen();
  assert.equal(h.traces.get(old.id).stop_reason, null);
  assert.equal(h.traces.get(interrupted.id).stop_reason, 'interrupted');
  assert.equal(h.traces.get(blocked.id).stop_reason, 'blocked');
});

test('an optional repair failure cannot relabel an answer that subsequently completed', t => {
  const h = harness(t), trace = h.traces.begin({question: 'Explain the observations.'});
  trace.observe({type: 'model_call', kind: 'repair', ok: false, stop_reason: 'truncated'});
  trace.observe({type: 'answer', text: 'The checked part remains.', stop_reason: 'answered'});
  trace.end({answer: 'The checked part remains.'});
  assert.equal(h.traces.get(trace.id).stop_reason, 'answered');
});
