// Per-call records (latency plan item 4, 2026-11-09): every model call of a turn leaves one record in the turn's trace
// with which call it was, the model, how long it took, when its first output arrived, and how much of its input the
// provider served from cache. The meter must never change what the call does.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createHash } from 'node:crypto';
import { meterModelCall } from '../latency/model-calls.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

function store(t) {
  const home = mkdtempSync(join(tmpdir(), 'model-calls-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  return home;
}

test('a metered call records its timing, model and cached against uncached input, and passes the call through', async () => {
  let clock = 1000;
  const records = [], seen = { deltas: [], usage: [], options: null };
  const usage = { provider: 'claude', model: 'model-a', input_tokens: 1000, cached_input_tokens: 800, cache_write_input_tokens: 150, api_ms: 900, output_tokens: 40, context_window: null, scope: 'cumulative request input, including cached tokens' };
  const call = async (input, options) => {
    seen.options = options; seen.input = input;
    clock += 700; options.onDelta('{"co');
    clock += 250; options.onDelta('ntent"');
    options.onUsage(usage);
    clock += 50;
    return { content: 'ok', tool_calls: [] };
  };
  const metered = meterModelCall(call, { record: r => records.push(r), provider: () => 'claude', now: () => clock });
  const input = { messages: [{ role: 'user', content: 'q' }], tools: [] };
  const reply = await metered(input, { kind: 'gate', tag: 'mechanical', effort: 'low', signal: 'the-signal', onDelta: d => seen.deltas.push(d), onUsage: u => seen.usage.push(u) });

  assert.deepEqual(reply, { content: 'ok', tool_calls: [] }, 'the reply is the call\'s own');
  assert.equal(seen.input, input, 'the input reaches the call unchanged');
  assert.deepEqual(seen.deltas, ['{"co', 'ntent"'], 'streamed output still reaches the caller');
  assert.deepEqual(seen.usage, [usage], 'the usage the caller sees is the provider\'s object, unchanged');
  assert.equal(seen.options.signal, 'the-signal'); assert.equal(seen.options.effort, 'low');
  assert.ok(!('kind' in seen.options) && !('tag' in seen.options), 'the meter\'s own labels never reach the provider');
  assert.deepEqual(records, [{ type: 'model_call', kind: 'gate', tag: 'mechanical', effort: 'low', provider: 'claude', model: 'model-a', ms: 1000, ttft_ms: 700, decode_ms: 300, api_ms: 900,
    input_tokens: 1000, cached_input_tokens: 800, uncached_input_tokens: 200, cache_write_input_tokens: 150, output_tokens: 40,
    messages_chars: JSON.stringify(input.messages).length, messages_prefix_shared_chars: null, tools_sha256: createHash('sha256').update(JSON.stringify(input.tools)).digest('hex').slice(0, 16), ok: true }]);
});

test('a call that fails is recorded and still fails; what the provider did not report is null, never a guess', async () => {
  let clock = 0;
  const records = [];
  const metered = meterModelCall(async () => { clock += 420; throw Error('Claude request failed; check Claude login status'); }, { record: r => records.push(r), provider: () => 'claude', now: () => clock });
  await assert.rejects(metered({ messages: [] }, { effort: 'high' }), /Claude request failed/);
  assert.equal(records.length, 1);
  const r = records[0];
  assert.equal(r.ok, false); assert.match(r.error, /Claude request failed/);
  assert.equal(r.ms, 420); assert.equal(r.kind, null); assert.equal(r.effort, 'high');
  for (const k of ['ttft_ms', 'decode_ms', 'api_ms', 'model', 'input_tokens', 'cached_input_tokens', 'uncached_input_tokens', 'cache_write_input_tokens', 'output_tokens']) assert.equal(r[k], null, `${k} is null when nothing was streamed or reported`);
});

test('input with no cache count is not split', async () => {
  const records = [];
  const metered = meterModelCall(async (input, options) => { options.onUsage({ provider: 'openai', input_tokens: 500, output_tokens: 20 }); return { content: '', tool_calls: [] }; }, { record: r => records.push(r), provider: () => 'openai' });
  await metered({ messages: [] });
  assert.equal(records[0].input_tokens, 500);
  assert.equal(records[0].cached_input_tokens, null); assert.equal(records[0].uncached_input_tokens, null, 'uncached is unknown, not 500');
});

test('a call that moved to the fallback provider says where it started', async () => {
  let current = 'codex';
  const records = [];
  const metered = meterModelCall(async (input, options) => { current = 'claude'; options.onUsage({ provider: 'claude', model: 'model-b', input_tokens: 10, output_tokens: 1 }); return { content: '', tool_calls: [] }; }, { record: r => records.push(r), provider: () => current });
  await metered({ messages: [] });
  assert.equal(records[0].provider, 'claude'); assert.equal(records[0].switched_from, 'codex');
});

test('a record sink that throws never fails the turn\'s call', async () => {
  const metered = meterModelCall(async () => ({ content: 'fine', tool_calls: [] }), { record: () => { throw Error('disk full'); } });
  assert.deepEqual(await metered({ messages: [] }), { content: 'fine', tool_calls: [] });
});

test('labels a caller adds are kept on the record, never sent to the provider, and never replace a measurement', async () => {
  const records = [];
  let sent = null;
  const metered = meterModelCall(async (input, options) => { sent = options; return { content: '', tool_calls: [] }; }, { record: r => records.push(r), provider: () => 'claude', now: () => 5 });
  await metered({ messages: [] }, { labels: { budget_ms: 60000, budget_spent_ms: 80000, ms: 999, provider: 'someone-else' } });
  assert.ok(!('labels' in sent), 'labels stay with the meter');
  assert.equal(records[0].budget_ms, 60000); assert.equal(records[0].budget_spent_ms, 80000);
  assert.equal(records[0].ms, 0, 'a label cannot overwrite the measured time'); assert.equal(records[0].provider, 'claude');
});

test('the trace keeps each call and names the step or the repair it belonged to', t => {
  const traces = createTurnTraces({ home: store(t) });
  t.after(() => traces.close?.());
  const call = (extra = {}) => ({ type: 'model_call', kind: null, tag: 'synthesis', effort: 'high', provider: 'claude', model: 'model-a', ms: 2000, ttft_ms: 1500, decode_ms: 500, api_ms: 1800, input_tokens: 9000, cached_input_tokens: 7000, uncached_input_tokens: 2000, cache_write_input_tokens: 0, output_tokens: 300, ok: true, ...extra });
  const trace = traces.begin({ threadId: 'th', question: 'BTC funding?' });
  for (const e of [
    call({ kind: 'gate', tag: null, effort: 'low', ms: 800 }),
    call({ kind: 'recall', tag: null, ms: 600 }),
    call({ tag: 'mechanical', ms: 1100 }), { type: 'phase', name: 'model', ms: 1100, step: 1 },
    call({ tag: 'mechanical', ms: 900 }), call({ ms: 2100 }), { type: 'phase', name: 'model', ms: 3000, step: 2 },
    call({ tag: 'mechanical', ms: 700 }), { type: 'phase', name: 'check', ms: 750, repair_ms: 700 },
    call({ ms: 50, ok: false, error: 'aborted' }),
  ]) trace.observe(e);
  trace.end({ answer: 'Funding is flat.' });

  const stored = traces.get(trace.id);
  assert.deepEqual(stored.calls.map(c => [c.kind, c.step ?? null, c.ms]), [['gate', null, 800], ['recall', null, 600], ['step', 1, 1100], ['step', 2, 900], ['step', 2, 2100], ['repair', null, 700], [null, null, 50]],
    'a step re-asked keeps both calls; a call no phase claimed stays unattributed');
  assert.deepEqual(stored.calls[2], { kind: 'step', step: 1, tag: 'mechanical', effort: 'high', provider: 'claude', model: 'model-a', ms: 1100, ttft_ms: 1500, decode_ms: 500, api_ms: 1800, input_tokens: 9000, cached_input_tokens: 7000, uncached_input_tokens: 2000, cache_write_input_tokens: 0, output_tokens: 300, ok: true });
  assert.equal(stored.calls.at(-1).error, 'aborted');
  assert.deepEqual(stored.phases, { model: 4100, check: 750, repair: 700 }, 'phase timings are unchanged by the records');
});

test('a trace store from before the records gains them and still reads its old turns', t => {
  const home = store(t), old = new DatabaseSync(join(home, 'traces.sqlite'));
  old.exec(`CREATE TABLE turn_traces (id TEXT PRIMARY KEY, thread_id TEXT, question TEXT NOT NULL, provider TEXT, started_at INTEGER NOT NULL, finished_at INTEGER,
    playbook TEXT, groups TEXT NOT NULL, tools TEXT NOT NULL, refs TEXT NOT NULL, policy TEXT NOT NULL, outcome TEXT, answer_chars INTEGER, error TEXT, phases TEXT)`);
  old.prepare("INSERT INTO turn_traces (id, thread_id, question, started_at, groups, tools, refs, policy, outcome, phases) VALUES ('old-turn', 'th', 'Old?', 1, '[]', '[]', '[]', '{}', 'answered', '{\"model\":5}')").run();
  old.close();
  const traces = createTurnTraces({ home });
  t.after(() => traces.close?.());
  assert.equal(traces.get('old-turn').calls, null, 'an old turn has no records, and says so with null');
  assert.deepEqual(traces.get('old-turn').phases, { model: 5 });
  const trace = traces.begin({ threadId: 'th', question: 'New?' });
  trace.observe({ type: 'model_call', kind: 'gate', ms: 10, ok: true });
  trace.end({ answer: 'ok' });
  assert.equal(traces.get(trace.id).calls.length, 1);
});

test('a real turn through the meter: every step\'s call is in the trace, beside the time its tools took', async t => {
  const traces = createTurnTraces({ home: store(t) });
  t.after(() => traces.close?.());
  const trace = traces.begin({ threadId: 'th', question: 'Is BTC funding rich?' });
  const tool = { name: 'get_funding', description: 'get_funding', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => new Promise(resolve => setTimeout(() => resolve({ kind: 'perp_funding', venue: 'hyperliquid', symbol: 'BTC', rate: 0.0001 }), 30)) };
  const replies = [{ tool_calls: [{ id: 'a', function: { name: 'get_funding', arguments: { coin: 'BTC' } } }] }, { content: 'Funding is small.', tool_calls: [] }];
  let n = 0;
  const provider = async (input, options) => { options.onUsage?.({ provider: 'claude', model: 'model-a', input_tokens: 100 + n, cached_input_tokens: 60, output_tokens: 5 }); return replies[Math.min(n++, replies.length - 1)]; };
  const metered = meterModelCall(provider, { record: r => trace.observe(r), provider: () => 'claude' });
  await runAgentTurn({ question: 'Is BTC funding rich?', tools: [tool], emit: e => trace.observe(e), modelCall: (input, options = {}) => metered(input, { tag: options.effort_tag, effort: options.effort, onDelta: options.onDelta, onReset: options.onReset, signal: options.signal }) });
  trace.end({ answer: 'Funding is small.' });

  const stored = traces.get(trace.id), steps = stored.calls.filter(c => c.kind === 'step');
  assert.equal(stored.calls.length, n, 'one record per model call made');
  assert.ok(steps.some(c => c.step === 0) && steps.some(c => c.step === 1), `both steps are attributed, numbered from 0 as the agent's phase events number them: ${JSON.stringify(stored.calls.map(c => [c.kind, c.step]))}`);
  assert.ok(steps.every(c => c.model === 'model-a' && c.cached_input_tokens === 60 && c.uncached_input_tokens === c.input_tokens - 60 && Number.isFinite(c.ms)));
  assert.ok(stored.phases.fetch >= 25, `the tool's time is in the fetch phase: ${JSON.stringify(stored.phases)}`);
});

test('a record says whether the conversation only grew and whether the tool list changed', async () => {
  const records = [];
  const metered = meterModelCall(async (input, options) => {
    options.onUsage({ provider: 'codex', input_tokens: 100, cached_input_tokens: 0 });
    return { content: '', tool_calls: [] };
  }, { record: r => records.push(r), provider: () => 'codex' });
  const messages = [{ role: 'user', content: 'q' }];
  await metered({ messages, tools: [] });
  await metered({ messages: [...messages, { role: 'tool', content: 'r' }], tools: [] });
  await metered({ messages: [{ role: 'system', content: 'changed' }, ...messages], tools: [{ name: 'a' }] });

  const size = JSON.stringify(messages).length;
  assert.equal(records[0].messages_prefix_shared_chars, null, 'the first call has no previous prompt to compare with');
  assert.equal(records[1].messages_prefix_shared_chars, size - 1, 'an appended tool result keeps the conversation prefix');
  assert.ok(records[2].messages_prefix_shared_chars < size - 1, 'a rewrite before the conversation is visible in the record');
  assert.equal(records[0].tools_sha256, records[1].tools_sha256, 'the same tool list has the same fingerprint');
  assert.notEqual(records[1].tools_sha256, records[2].tools_sha256, 'a changed tool list has a different fingerprint');
});

test('a call records the evidence handles its tool results carried', t => {
  const traces = createTurnTraces({ home: store(t) });
  t.after(() => traces.close?.());
  const trace = traces.begin({ threadId: 'th', question: 'Frozen?' });
  trace.observe({ type: 'evidence_ref', evidence_id: 'ev_0123456789abcdef' });
  trace.observe({ type: 'model_call', kind: 'step', ms: 1, ok: true });
  trace.observe({ type: 'model_call', kind: 'step', ms: 1, ok: true });
  trace.end({ answer: 'ok' });
  assert.deepEqual(traces.get(trace.id).calls[0].evidence_ids, ['ev_0123456789abcdef'], 'the next call names the result it read');
  assert.equal(traces.get(trace.id).calls[1].evidence_ids, undefined, 'a later call without a new result has none');
});
