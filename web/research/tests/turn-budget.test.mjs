// Turn latency budget (latency plan item 4, 2026-11-09): once a turn's time is spent and it already holds results, the
// next step that would pick more tools answers from what is there. Calls that offer no tools, and turns with nothing
// gathered, are left alone.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createTurnBudget, turnBudgetMs, budgetNotice, BUDGET_NOTE, DEFAULT_TURN_BUDGET_MS } from '../latency/turn-budget.mjs';
import { meterModelCall } from '../latency/model-calls.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const TOOLS = [{ type: 'function', function: { name: 'get_funding' } }];
const step = () => ({ messages: [{ role: 'user', content: 'q' }], tools: TOOLS });

function harness({ ms = 60_000, reply = { content: 'Answer.', tool_calls: [] } } = {}) {
  const h = { clock: 0, seen: [], spent: [] };
  h.budget = createTurnBudget({ ms, now: () => h.clock, onSpent: info => h.spent.push(info) });
  h.call = h.budget.wrap(async (input, options) => { h.seen.push({ input, options }); return typeof reply === 'function' ? reply(input) : reply; });
  return h;
}

test('inside the budget a step call is passed through untouched', async () => {
  const h = harness(), input = step(), options = { effort: 'low' };
  h.budget.gathered(); h.clock = 59_999;
  await h.call(input, options);
  assert.equal(h.seen[0].input, input, 'the same input object reaches the provider');
  assert.equal(h.seen[0].options, options);
  assert.deepEqual(h.spent, [], 'nothing is announced');
});

test('once the budget is spent, a turn that holds results answers from them: tools withheld, one instruction added', async () => {
  const h = harness(), input = step();
  h.clock = 20_000; h.budget.gathered();
  h.clock = 50_000; h.budget.gathered();
  h.clock = 62_000;
  const reply = await h.call(input, { effort: 'low', labels: { note: 'kept' } });

  const sent = h.seen[0].input;
  assert.deepEqual(sent.tools, [], 'no tools are offered, so no further lookup can start');
  assert.deepEqual(sent.messages, [...input.messages, { role: 'system', content: BUDGET_NOTE }], 'the instruction follows the conversation');
  assert.equal(input.tools, TOOLS, 'the caller\'s input is not changed'); assert.equal(input.messages.length, 1);
  assert.equal(h.seen[0].options.effort, 'low');
  assert.deepEqual(h.seen[0].options.labels, { note: 'kept', budget_ms: 60_000, budget_spent_ms: 62_000 }, 'the call is labeled for its record');
  assert.deepEqual(reply, { content: 'Answer.', tool_calls: [] });
  assert.deepEqual(h.spent, [{ budget_ms: 60_000, spent_ms: 62_000, results: 2, newest_read_ms: 12_000, oldest_read_ms: 42_000 }], 'the person is told once, with how old the results are');

  h.clock = 70_000;
  await h.call(step(), {});
  assert.deepEqual(h.seen[1].input.tools, [], 'later steps stay answer-only');
  assert.equal(h.spent.length, 1, 'and are not announced again');
});

test('a spent budget does not stop a turn that has gathered nothing: there is nothing to answer from', async () => {
  const h = harness(), input = step();
  h.clock = 90_000;
  await h.call(input, {});
  assert.equal(h.seen[0].input, input);
  assert.deepEqual(h.spent, []);
});

test('calls that offer no tools (the gate, the recall judge, a claim repair) are never changed', async () => {
  const h = harness(), input = { messages: [{ role: 'user', content: 'repair this sentence' }], tools: [] };
  h.budget.gathered(); h.clock = 90_000;
  await h.call(input, {});
  assert.equal(h.seen[0].input, input);
  assert.deepEqual(h.spent, []);
});

test('a forced step that answers and still names tools loses the tool calls; one that only names tools is left to the loop', async () => {
  const both = harness({ reply: { content: 'Funding is small.', tool_calls: [{ function: { name: 'get_funding', arguments: {} } }] } });
  both.budget.gathered(); both.clock = 61_000;
  assert.deepEqual(await both.call(step(), {}), { content: 'Funding is small.', tool_calls: [] });

  const only = { content: '', tool_calls: [{ function: { name: 'get_funding', arguments: {} } }] }, h = harness({ reply: only });
  h.budget.gathered(); h.clock = 61_000;
  assert.equal(await h.call(step(), {}), only, 'with no answer to keep, the reply is the provider\'s own');
});

test('a budget of 0 is off', async () => {
  const h = harness({ ms: 0 }), input = step();
  h.budget.gathered(); h.clock = 10_000_000;
  await h.call(input, {});
  assert.equal(h.seen[0].input, input);
});

test('an announcement that throws never fails the turn\'s call', async () => {
  let clock = 0;
  const budget = createTurnBudget({ ms: 1000, now: () => clock, onSpent: () => { throw Error('stream closed'); } });
  budget.gathered(); clock = 2000;
  assert.deepEqual(await budget.wrap(async () => ({ content: 'ok', tool_calls: [] }))(step(), {}), { content: 'ok', tool_calls: [] });
});

test('the budget in force comes from RESEARCH_TURN_BUDGET_MS, else the default', () => {
  assert.equal(DEFAULT_TURN_BUDGET_MS, 60_000);
  assert.equal(turnBudgetMs({}), 60_000);
  assert.equal(turnBudgetMs({ RESEARCH_TURN_BUDGET_MS: '' }), 60_000);
  assert.equal(turnBudgetMs({ RESEARCH_TURN_BUDGET_MS: '25000' }), 25_000);
  assert.equal(turnBudgetMs({ RESEARCH_TURN_BUDGET_MS: '0' }), 0, '0 turns it off');
  assert.equal(turnBudgetMs({ RESEARCH_TURN_BUDGET_MS: 'soon' }), 60_000, 'an unreadable value is not a budget');
  assert.equal(turnBudgetMs({ RESEARCH_TURN_BUDGET_MS: '-5' }), 60_000);
});

test('the line shown to the person says what was spent and how old the results are', () => {
  assert.equal(budgetNotice({ budget_ms: 60_000, spent_ms: 62_400, results: 2, newest_read_ms: 12_000, oldest_read_ms: 42_000 }),
    'Answering from the 2 results already read (60 s limit for new lookups reached; charts of them can still be drawn)');
  assert.equal(budgetNotice({ budget_ms: 60_000, spent_ms: 75_000, results: 1, newest_read_ms: 9_000, oldest_read_ms: 9_000 }),
    'Answering from the 1 result already read (60 s limit for new lookups reached; charts of them can still be drawn)');
});

test('a real turn: the step after the budget is spent answers instead of looking up more, and its record says why', async t => {
  const home = mkdtempSync(join(tmpdir(), 'turn-budget-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const traces = createTurnTraces({ home });
  t.after(() => traces.close?.());
  const run = async ms => {
    let clock = 0, lookups = 0;
    const offered = [], spent = [], coins = ['BTC', 'ETH', 'SOL', 'HYPE', 'DOGE', 'XRP', 'LINK'];
    const trace = traces.begin({ threadId: 'th', question: 'Which perp funding is richest?' });
    const budget = createTurnBudget({ ms, now: () => clock, onSpent: info => spent.push(info) });
    // Each lookup takes 40 s on the test's clock.
    const tool = { name: 'get_funding', description: 'get_funding', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: ({ coin }) => { lookups += 1; clock += 40_000; return { kind: 'perp_funding', venue: 'hyperliquid', symbol: coin }; } };
    // This model always wants one more lookup while it is offered tools.
    const provider = async input => { offered.push(input.tools.length); return input.tools.length ? { tool_calls: [{ id: `c${offered.length}`, function: { name: 'get_funding', arguments: { coin: coins[offered.length - 1] } } }] } : { content: 'Funding is small across the names checked.', tool_calls: [] }; };
    const metered = meterModelCall(provider, { record: r => trace.observe(r), provider: () => 'claude' }), budgeted = budget.wrap(metered);
    const answer = await runAgentTurn({ question: 'Which perp funding is richest?', tools: [tool], emit: e => { if (e.type === 'tool_progress' && e.status === 'completed') budget.gathered(); trace.observe(e); },
      modelCall: (input, options = {}) => budgeted(input, { tag: options.effort_tag, effort: options.effort, onDelta: options.onDelta, onReset: options.onReset, signal: options.signal }) });
    trace.end({ answer });
    return { answer, lookups, offered, spent, calls: traces.get(trace.id).calls };
  };

  const cut = await run(60_000);
  assert.equal(cut.lookups, 2, 'two lookups fit in the budget; a third is never started');
  assert.deepEqual(cut.offered.map(n => n > 0), [true, true, false], 'the third step is offered no tools');
  assert.equal(cut.answer, 'Funding is small across the names checked.');
  assert.equal(cut.spent.length, 1); assert.equal(cut.spent[0].results, 2); assert.equal(cut.spent[0].spent_ms, 80_000);
  assert.deepEqual(cut.calls.map(c => [c.kind, c.budget_ms ?? null, c.budget_spent_ms ?? null]), [['step', null, null], ['step', null, null], ['step', 60_000, 80_000]], 'only the forced call\'s record carries the budget');

  const uncut = await run(0);
  assert.equal(uncut.lookups, 5, 'fixture: without a budget the same turn runs to the loop\'s own step limit');
  assert.deepEqual(uncut.spent, []);
});

// A chart being drawn at second 60 was dropped with the lookups (2026-11-11): tools that only present evidence already
// read stay offered, and a visual call is kept while a lookup call is dropped.
test('after the budget, presentation tools stay offered and their calls are kept; lookups are not', async () => {
  const visual = { type: 'function', function: { name: 'visualize_data', parameters: {} } }, lookup = { type: 'function', function: { name: 'get_funding', parameters: {} } };
  const h = harness({ reply: { content: '', tool_calls: [{ id: 'v', function: { name: 'visualize_data', arguments: { evidence_id: 'ev_0000000000000001' } } }, { id: 'l', function: { name: 'get_funding', arguments: { coin: 'ETH' } } }] } });
  h.clock = 10_000; h.budget.gathered(); h.clock = 61_000;
  const reply = await h.call({ messages: [{ role: 'user', content: 'chart it' }], tools: [visual, lookup] }, {});
  assert.deepEqual(h.seen[0].input.tools.map(t => t.function.name), ['visualize_data'], 'only the presentation tool is offered');
  assert.deepEqual(reply.tool_calls.map(c => c.function.name), ['visualize_data'], 'the visual call is kept, the lookup dropped');
});

test('catalog and renderer discovery cannot force an answer before any research result',async()=>{
 const h=harness(),input=step();h.clock=90000;
 for(const tool of ['launcher_search','load_tools','ui_catalog','list_data_catalog'])h.budget.gathered(tool);
 await h.call(input,{});assert.equal(h.seen[0].input,input);assert.equal(h.spent.length,0);
 h.budget.gathered('research_workspace');await h.call(input,{});assert.deepEqual(h.seen[1].input.tools,[]);assert.equal(h.spent.length,1);
});
