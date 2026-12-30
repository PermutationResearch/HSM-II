// The agent loop's latency rules (brief §14, 2026-11-08), through a real turn: source reads in one step run together and
// each lands as soon as it is ready, the model still reads them in call order, a source past its deadline is reported
// and the turn goes on, and a step that only picks tools (groups loaded, no tool run yet) uses the mechanical effort.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { createSourceCalls } from '../latency/source-calls.mjs';

const wait = (ms, value) => new Promise(resolve => setTimeout(() => resolve(value), ms));
const tool = (name, ms, data) => ({ name, description: name, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => wait(ms, data) });
const slowSearch = ms => tool('search_polymarket', ms, { kind: 'polymarket', source: 'Polymarket Gamma', query: 'btc', events: [] });
const fastFunding = tool('get_funding', 5, { kind: 'perp_funding', venue: 'hyperliquid', symbol: 'BTC', rate: 0.0001 });
const twoReads = { tool_calls: [{ id: 'a', function: { name: 'search_polymarket', arguments: { query: 'btc' } } }, { id: 'b', function: { name: 'get_funding', arguments: { coin: 'BTC' } } }] };
function sources(t, options = {}) {
  const home = mkdtempSync(join(tmpdir(), 'agent-latency-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  const calls = createSourceCalls({ home, tools: ['search_polymarket', 'get_funding'], ...options }); t.after(() => calls.close());
  return calls;
}
async function turn({ tools, replies, sourceCalls, question = 'Is BTC funding rich, and what does Polymarket price?' }) {
  const calls = [], events = [];
  const answer = await runAgentTurn({ question, tools, sourceCalls, emit: e => events.push(e),
    modelCall: async (input, options) => { calls.push({ input, effort: options.effort_tag }); return replies[Math.min(calls.length - 1, replies.length - 1)]; } });
  return { answer, calls, events };
}

test('source reads in one step run together, land as each is ready, and reach the model in call order', async t => {
  // Measure the reads themselves. Opening the store and running a second model
  // turn can take longer than the reads on a busy CI runner.
  const spans = [];
  const measured = tool => ({ ...tool, async handler(...args) {
    const span = { start: performance.now() };
    spans.push(span);
    try { return await tool.handler(...args); }
    finally { span.end = performance.now(); }
  } });
  const { calls, events } = await turn({ tools: [slowSearch(120), fastFunding].map(measured), sourceCalls: sources(t), replies: [twoReads, { content: 'Funding is calm.', tool_calls: [] }] });
  const landed = events.filter(e => e.type === 'tool_timing').map(e => e.data.name);
  assert.deepEqual(landed, ['get_funding', 'search_polymarket'], 'the fast read shows first');
  assert.equal(spans.length, 2);
  assert.ok(spans[1].start < spans[0].end, 'the second read starts before the first finishes');
  assert.ok(Math.max(...spans.map(s => s.end)) - spans[0].start < 240, 'the reads finish within 240 ms');
  const read = calls[1].input.messages.filter(m => m.role === 'tool').map(m => m.tool_name);
  assert.deepEqual(read, ['search_polymarket', 'get_funding'], 'the model reads results in the order it asked');
});

test('a source past its deadline is reported to the model and the turn goes on', async t => {
  const { calls, answer } = await turn({ tools: [slowSearch(300), fastFunding], sourceCalls: sources(t, { deadlineMs: 40 }), replies: [twoReads, { content: 'Funding is calm; Polymarket did not answer.', tool_calls: [] }] });
  const search = calls[1].input.messages.find(m => m.role === 'tool' && m.tool_name === 'search_polymarket');
  assert.match(search.content, /search_polymarket timed out after 0\.04 s \(the per-source deadline\)/);
  assert.match(answer, /Funding is calm/);
});

const load = { tool_calls: [{ id: 'l', function: { name: 'load_tools', arguments: { groups: ['perps', 'prediction'], why: 'w' } } }] };

test('a light step that answers in prose is redone at standard effort even when the loader asked for mechanical', async t => {
  // The 2026-11-21 benchmark: "Show the BTC order book depth on Backpack" loaded its group at mechanical effort, the
  // light step answered without a tool, and the redo ran at mechanical too and answered without a tool again.
  const lightLoad = { tool_calls: [{ id: 'l', function: { name: 'load_tools', arguments: { groups: ['perps'], why: 'simple lookup', effort: 'mechanical' } } }] };
  const { calls } = await turn({ question: 'Show BTC funding', tools: [fastFunding], sourceCalls: sources(t), replies: [lightLoad, { content: 'The tool is not available.', tool_calls: [] }, { content: 'Funding is calm.', tool_calls: [] }] });
  assert.equal(calls.length, 3);
  assert.equal(calls[1].effort, 'mechanical', 'the light step after loading');
  assert.equal(calls[2].effort, 'standard', 'the redo of its prose answer never runs below standard');
});

test('once groups are loaded and before a tool runs, a step uses the mechanical effort; synthesis keeps the standard one', async t => {
  const open = await turn({ question: 'Look into this for me', tools: [slowSearch(5), fastFunding], sourceCalls: sources(t), replies: [load, twoReads, { content: 'Funding is calm.', tool_calls: [] }] });
  assert.deepEqual(open.calls.map(c => c.effort), ['standard', 'mechanical', 'standard'], 'an open first step, which may answer outright, keeps its effort');
  const routed = await turn({ tools: [slowSearch(5), fastFunding], sourceCalls: sources(t), replies: [twoReads, { content: 'Funding is calm.', tool_calls: [] }] });
  assert.deepEqual(routed.calls.map(c => c.effort), ['mechanical', 'standard'], 'a playbook preloads groups, so its first step only picks tools');
});

test('a light step that answers without tools is asked again at the standard effort; a no-tool answer is one call', async t => {
  const { calls, answer } = await turn({ question: 'Look into this for me', tools: [fastFunding], sourceCalls: sources(t), replies: [load, { content: 'Probably fine.', tool_calls: [] }, { content: 'A considered answer.', tool_calls: [] }] });
  assert.deepEqual(calls.map(c => c.effort), ['standard', 'mechanical', 'standard']);
  assert.equal(answer, 'A considered answer.');
  const direct = await turn({ question: 'Explain what a perpetual future is', tools: [fastFunding], sourceCalls: sources(t), replies: [{ content: 'A perpetual future never expires.', tool_calls: [] }] });
  assert.deepEqual(direct.calls.map(c => c.effort), ['standard'], 'a question answered without tools costs one call');
});

test('an answer streams with its figures masked, keeps identifiers, and is not cleared before the checked answer', async t => {
  const events = [], draft = 'HIP-4 traded 1,250 contracts, up 3.5% in Q4.';
  await runAgentTurn({ question: 'Explain HIP-4', tools: [], sourceCalls: sources(t), emit: e => events.push(e),
    modelCall: async (_, { onDelta }) => { for (const c of JSON.stringify({ content: draft, tool_calls: [] })) onDelta(c); return { content: draft, tool_calls: [] }; } });
  const previews = events.filter(e => e.type === 'answer_preview').map(e => e.text);
  assert.ok(previews.length > 5, 'the draft streams in many steps');
  assert.equal(previews.at(-1), 'HIP-4 traded  contracts, up % in Q4.', 'figures are placeholders; identifiers stay readable');
  assert.ok(previews.every(text => !/\d(?<!HIP-4|Q4)/.test(text.replace(/HIP-4|Q4/g, ''))), 'no unchecked figure is ever shown');
  assert.equal(events.some(e => e.type === 'preview_clear'), false, 'the draft stays until the answer replaces it');
  assert.ok(events.findIndex(e => e.type === 'answer') > events.findLastIndex(e => e.type === 'answer_preview'));
});

test('no draft shows before a tool has run; the answer written from the tools streams', async t => {
  const events = [];let step = 0;
  await runAgentTurn({ question: 'Is BTC funding rich?', tools: [fastFunding], sourceCalls: sources(t), emit: e => events.push(e),
    modelCall: async (_, { onDelta }) => { if (step++ === 0) { onDelta('{"content":"Probably fine, funding looks normal"'); return { content: 'Probably fine, funding looks normal', tool_calls: [{ id: 'f', function: { name: 'get_funding', arguments: {} } }] }; }
      for (const c of JSON.stringify({ content: 'Funding is calm.', tool_calls: [] })) onDelta(c); return { content: 'Funding is calm.', tool_calls: [] }; } });
  const tool = events.findIndex(e => e.type === 'tool_timing'), previews = events.map((e, i) => [e, i]).filter(([e]) => e.type === 'answer_preview');
  assert.ok(tool >= 0, 'the tool ran');
  assert.ok(previews.every(([, i]) => i > tool), 'text from a step that ends in tool calls never shows as an answer');
  assert.equal(previews.at(-1)?.[0].text, 'Funding is calm.', 'the answer after the tools still streams');
});

test('a draft with {{value}} references keeps streaming; a spelled-out quantity waits for the check', async t => {
  const run = async draft => { const events = [];
    await runAgentTurn({ question: 'Explain', tools: [], sourceCalls: sources(t), emit: e => events.push(e),
      modelCall: async (_, { onDelta }) => { for (const c of JSON.stringify({ content: draft, tool_calls: [] })) onDelta(c); return { content: draft, tool_calls: [] }; } });
    return events.filter(e => e.type === 'answer_preview').map(e => e.text); };
  const refs = await run('Funding sits at {{funding.rate}} on Hyperliquid. Open interest is steady.');
  assert.equal(refs.at(-1), 'Funding sits at  on Hyperliquid. Open interest is steady.', 'a reference becomes a placeholder, not a blank draft');
  assert.ok(refs.every(text => !text.includes('{{')), 'a half-written reference never shows');
  const spelled = await run('Funding is calm. It rose twelve percent this week. Basis is flat.');
  assert.equal(spelled.at(-1), 'Funding is calm. ', 'the sentence with a spelled-out quantity, and what follows, waits');
  assert.ok(spelled.every(text => !/twelve/.test(text)), 'a spelled-out quantity never streams unchecked');
});
