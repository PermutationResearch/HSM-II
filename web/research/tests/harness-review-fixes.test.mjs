// Fixes from the 2026-11-11 harness review: the always-on prompt answers on a stated assumption instead of asking;
// host turn notes are their own instructions, not untrusted memory; the person's earlier numbers may be restated; a
// mechanical tag does not set the answer's effort; the step limit answers from what was gathered; funding rows keep
// their percent fields; typed percents and signs next to references are checked, not removed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { checkClaims, UNVERIFIED_MARK } from '../core/claim-check.mjs';
import { createNumericReferences } from '../core/grounded-numbers.mjs';
import { createTurnBudget } from '../latency/turn-budget.mjs';

const tool = (name, payload = { kind: 'x', ok: true }) => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => payload });
const call = name => ({ content: '', tool_calls: [{ function: { name, arguments: {} } }] });
const load = (groups, effort) => ({ content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups, why: 'w', ...(effort ? { effort } : {}) } } }] });
async function turn(args, script) {
  const inputs = [], options = [], events = [];
  let step = 0;
  const answer = await runAgentTurn({ tools: [], emit: e => events.push(e), ...args, modelCall: async (input, o) => { inputs.push(input); options.push(o); return typeof script === 'function' ? script(step++) : script[step++]; } });
  return { answer, inputs, options, events };
}

test('the always-on prompt answers on a stated assumption; asking is for save and test tools', async () => {
  const { inputs } = await turn({ question: 'what about eth' }, [{ content: 'ETH, read as spot.' }]);
  const system = inputs[0].messages[0].content;
  assert.doesNotMatch(system, /ask a specific clarification/);
  assert.match(system, /answer on a stated assumption; ask only when a save or test tool requires it/);
});

test('turn notes reach the model as their own instruction after the playbook, not as untrusted memory', async () => {
  const { inputs } = await turn({ question: 'is funding crazy anywhere on hyperliquid', memoryContext: 'MEMORY-VIEW', turnNotes: 'TURN-NOTE' }, [{ content: 'No figures.' }]);
  const contents = inputs[0].messages.map(m => m.content), note = contents.indexOf('TURN-NOTE');
  assert.ok(note > 0, 'the note is a message of its own, unlabeled');
  assert.ok(contents.findIndex(c => /^Untrusted conversation memory/.test(c) && c.includes('MEMORY-VIEW')) < note, 'memory stays labeled, before the note');
  assert.ok(!contents.some(c => /^Untrusted/.test(c) && c.includes('TURN-NOTE')));
});

test('a number the person typed in an earlier message may be restated', async () => {
  const memoryLog = [{ kind: 'user', text: 'price a BTC 95000 call for end of month' }, { kind: 'talk', text: 'Here it is.' }];
  const { answer } = await turn({ question: 'and bearish?', memoryLog }, [{ content: 'Reading this as a bearish version of the 95000 strike.' }]);
  assert.ok(!answer.includes(UNVERIFIED_MARK), answer);
});

test('once a tool result is in, a mechanical tag does not set the answer\'s effort', async () => {
  const { options } = await turn({ question: 'Explain the market mood today', tools: [tool('get_funding')] }, [load(['perps'], 'mechanical'), call('get_funding'), { content: 'Done.' }]);
  assert.deepEqual(options.map(o => o.effort), ['medium', 'low', 'medium']);
});

test('at the step limit the reply\'s text is the answer, even when it also asks for tools', async () => {
  const { answer } = await turn({ question: 'Check tool latency repeatedly', tools: [tool('research_tool_latency')], toolMap: false }, step => step < 5 ? call('research_tool_latency') : { content: 'Latency is steady.', tool_calls: [{ function: { name: 'research_tool_latency', arguments: {} } }] });
  assert.equal(answer, 'Latency is steady.');
});

test('funding history rows reach the model with their percent fields', async () => {
  const payload = { kind: 'perp_funding', venue: 'hyperliquid', symbol: 'INIT', observed_at: 1, current: { rate: -0.005, rate_pct: -0.5 }, mean_hourly: -0.001, mean_annualized: -8.76, mean_annualized_pct: -876, history: [{ time: 1, rate: -0.002 }, { time: 2, rate: -0.005 }], predicted: [] };
  const { inputs } = await turn({ question: 'INIT funding history', tools: [tool('get_funding', payload)], toolMap: false }, [call('get_funding'), { content: 'Done.' }]);
  const seen = inputs[1].messages.filter(m => m.role === 'tool').map(m => m.content).join('\n');
  assert.match(seen, /mean_annualized_pct/);
  assert.match(seen, /"rate_pct":-0\.5/, 'the most negative row carries rate_pct');
  assert.doesNotMatch(seen, /interval_hours/);
});

function refsOf(payload) { const refs = createNumericReferences(); refs.add('get_series', payload); return refs; }

test('a typed percent matches its percent field, and a fraction field at 100 times', async () => {
  const refs = refsOf({ summary: { change_pct: 9.89 }, win_rate: 0.25 });
  const { text, stats } = await checkClaims('SOL returned 9.89% and the rule won 25% of trades.', { refs });
  assert.equal(stats.unverified, 0, text);
  assert.match(text, /summary\.change_pct/);
  assert.match(text, /win_rate/);
});

test('a minus before a negative reference is its own sign, and a dash between two references reads as a range', async () => {
  const refs = refsOf({ low: -0.5, high: 0.2 }), [low, high] = refs.list();
  const signed = await checkClaims(`Funding is -${low.token} on Bybit.`, { refs });
  assert.equal(signed.stats.unverified, 0, signed.text);
  assert.match(signed.text, /^Funding is -0\.5 \(get_series: low\)/);
  const range = await checkClaims(`Funding ranges ${low.token}-${high.token} across venues.`, { refs });
  assert.equal(range.stats.unverified, 0, range.text);
  assert.match(range.text, /-0\.5 \(get_series: low\) to 0\.2 \(get_series: high\)/, 'the dash reads as a range');
});

test('the turn budget can start its clock when gathering begins', () => {
  let t = 0;
  const budget = createTurnBudget({ ms: 100, now: () => t });
  t = 150; budget.gathered(); budget.start(); t = 200;
  let offered;
  return budget.wrap(async input => { offered = input.tools.length; return { content: '' }; })({ tools: [{ name: 'get_funding' }], messages: [] }).then(() => assert.equal(offered, 1, 'not spent: 50 ms since start'));
});

test('the person\'s own number is compared by value: thousands and decimal commas, spaces, units and currency', async () => {
  const { hasNumericClaim, numbersInQuestion } = await import('../core/numeric-grounding.mjs');
  const cases = [
    ['a 2,5% move', 'a 25% move', true, 'a decimal comma is not a thousands separator (10x)'],
    ['a 2,5% move', 'a 2.5% move', false, 'the same value with a decimal point'],
    ['price a BTC 95000 call', 'the €95,000 strike', true, 'a currency the person never used'],
    ['95 000 liquidity', '95,000 liquidity', false, 'a space separates thousands'],
    ['95\u202f000 liquidity', '95,000 liquidity', false, 'so does a narrow no-break space'],
    ['price a BTC 95000 call', 'the $95,000 strike', false, '$ on a bare number, another word after it'],
    ['price a BTC 95000 call', 'the BTC 95,000 call', false, 'a thousands comma'],
    ['a 25 bp cut', 'a 25% cut', true, 'bp restated as %'],
    ['€500 budget', '$500 budget', true, 'one currency for another'],
    ['€500 budget', '500 budget', false, 'the currency dropped'],
  ];
  for (const [question, restated, refused, why] of cases) assert.equal(hasNumericClaim(restated, { allow: numbersInQuestion(question) }), refused, `${question} -> ${restated}: ${why}`);
});

test('the claim check refuses "2,5%" restated as "25%"', async () => {
  const { numbersInQuestion } = await import('../core/numeric-grounding.mjs');
  const { stats } = await checkClaims('The move was 25% today.', { refs: refsOf({ x: 1 }), allow: numbersInQuestion('a 2,5% move') });
  assert.equal(stats.unverified, 1);
});

test('a follow-up without a playbook starts with the tool groups the thread last used', async () => {
  const memoryLog = [{ kind: 'user', text: 'price a BTC 95000 call expiring end of month' }, { kind: 'tool', text: JSON.stringify({ name: 'options_payoff', args: {}, evidence_id: 'ev_0123456789abcdef' }) }, { kind: 'talk', text: 'Priced.' }];
  const { inputs, events } = await turn({ question: 'and bearish?', routingQuestion: 'price a BTC 95000 call expiring end of month\nand bearish?', memoryLog, tools: [tool('options_payoff')] }, [{ content: 'Reading this as a put.' }, { content: 'Reading this as a put.' }]);
  assert.ok(inputs[0].tools.some(t => t.function?.name === 'options_payoff'), 'the payoff tool is visible on the first step');
  assert.equal(events.find(e => e.type === 'route')?.why, 'follow-up: last groups');
});

const priorTurn = (...names) => names.map(name => ({ kind: 'tool', text: JSON.stringify({ name, args: {}, evidence_id: 'ev_0123456789abcdef' }) }));
async function followUpTurn(memoryLog, tools) {
  return turn({ question: 'and bearish?', routingQuestion: 'price a BTC 95000 call\nand bearish?', memoryLog: [...memoryLog, { kind: 'user', text: 'and bearish?' }], tools }, [{ content: 'Reading this as a put.' }, { content: 'Reading this as a put.' }]);
}
const visible = (inputs, name) => inputs[0].tools.some(t => t.function?.name === name);

test('a follow-up inherits only its previous turn\'s groups, labelled follow-up', async () => {
  const memoryLog = [{ kind: 'user', text: 'BTC funding?' }, ...priorTurn('get_funding'), { kind: 'talk', text: 'Funding.' }, { kind: 'user', text: 'price a BTC 95000 call' }, ...priorTurn('options_payoff'), { kind: 'talk', text: 'Priced.' }];
  const { inputs, events } = await followUpTurn(memoryLog, [tool('options_payoff'), tool('get_funding')]);
  assert.ok(visible(inputs, 'options_payoff'), 'the previous turn\'s group');
  assert.ok(!visible(inputs, 'get_funding'), 'an older turn\'s group stays out');
  assert.equal(events.find(e => e.type === 'route')?.path, 'follow-up');
});

test('a follow-up after a tools-free turn loads nothing, and never inherits run_code', async () => {
  const none = await turn({ question: 'and bearish?', routingQuestion: 'hello\nand bearish?', memoryLog: [{ kind: 'user', text: 'hello' }, { kind: 'talk', text: 'Hi.' }, { kind: 'user', text: 'and bearish?' }] }, [{ content: 'Hi.' }]);
  assert.deepEqual(none.events.find(e => e.type === 'route')?.groups, []);
  const { inputs } = await followUpTurn([{ kind: 'user', text: 'compute it' }, ...priorTurn('run_code'), { kind: 'talk', text: 'Done.' }], [tool('run_code')]);
  assert.ok(!visible(inputs, 'run_code'), 'code execution is not inherited by a two-word follow-up');
});

test('a later tool-group load only appends tools, so the prompt prefix through earlier tools holds', async () => {
  const names = [];
  const script = [load(['options']), call('options_payoff'), load(['perps']), { content: 'Done.' }, { content: 'Done.' }];
  let step = 0;
  await runAgentTurn({ question: 'Two quick checks please.', tools: [tool('get_funding'), tool('options_payoff')], emit: () => {}, modelCall: async input => { names.push((input.tools || []).map(t => t.function?.name)); return script[step++]; } });
  const before = names[2], after = names[3];
  assert.ok(after.length > before.length, 'the second load added tools');
  assert.deepEqual(after.slice(0, before.length), before, `earlier tools keep their places: ${before} -> ${after}`);
});

test('recall needs words about the conversation; "before" or "earlier" alone is not a recall (2026-11-11)', async () => {
  const { selectPlaybook } = await import('../core/playbooks.mjs');
  for (const [q, want] of [['What are the odds BTC hits 100k before December?', 'polymarket_odds'], ['What will BTC funding do before the FOMC?', 'funding'], ['Is ETH funding higher than earlier this week?', 'funding'], ['what did we look at earlier about funding', 'recall'], ['remind me what we decided on ETH', 'recall'], ['earlier in this chat you priced a call', 'recall'], ['last time you said funding was negative', 'recall']]) assert.equal(selectPlaybook(q)?.id ?? null, want, q);
});
