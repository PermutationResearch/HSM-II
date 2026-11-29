// The routing eval's own checks: every case names real groups and tools that sit in those groups, the harness stops
// at the first data-tool call without reading data, and scoring counts confusion pairs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ROUTING_CASES, casesWithin, routeAsClient, routeOnce, scoreRouting } from '../../research/eval/routing-eval.mjs';
import { resolveSurfaceCall } from '../research/hosted-surface.mjs';
import { GROUPS, groupOf, CORE_TOOLS } from '../../research/core/tool-map.mjs';
import { researchTools } from '../research-mcp.mjs';

const SERVER_TOOLS = ['desk_capabilities', 'get_fundamentals', 'factor_breakdown', 'get_volatility', 'dream_now', 'dream_log', 'policy_report', 'run_policy_report', 'asset_memory', 'policy_versions', 'improve_policy', 'policy_review', 'rollback_policy', 'judge_decisions', 'flow_state', 'flow_screen', 'flow_watch', 'trigger_reputation', 'compare_venue_prices', 'create_card', 'update_card', 'list_cards', 'get_series', 'backfill_series', 'series_status', 'quality_check', 'export_data', 'series_label_stats', 'series_rule_search', 'series_backtest', 'series_regimes', 'correlation_study', 'freeze_hypothesis', 'create_watch', 'alert_history', 'list_watches', 'schedule_run', 'propose_ideas', 'market_pulse', 'recall_runs', 'source_health', 'create_pdf_report', 'present_watch', 'html_render', 'visualize_data'];

test('routing cases name real tools, valid groups and coherent negative controls', () => {
  assert.equal(ROUTING_CASES.length, 118);
  assert.equal(new Set(ROUTING_CASES.map(c => c.id)).size, ROUTING_CASES.length, 'ids are unique');
  const names = new Set([...researchTools({}, {}).map(t => t.name), ...SERVER_TOOLS]);
  for (const c of ROUTING_CASES) {
    for (const g of c.groups) assert.ok(GROUPS.some(x => x.id === g), `${c.id}: no group ${g}`);
    for (const t of c.tools) { assert.ok(names.has(t), `${c.id}: no tool ${t}`); assert.ok(c.groups.includes(groupOf(t)) || (!c.groups.length && CORE_TOOLS.includes(t)), `${c.id}: ${t} is in ${groupOf(t)}, not in ${c.groups}`); }
    for (const t of c.forbidden_tools || []) { assert.ok(names.has(t), `${c.id}: no forbidden tool ${t}`); assert.ok(!c.tools.includes(t), `${c.id}: ${t} is both expected and forbidden`); }
    if (c.expect_no_tool) assert.deepEqual(c.tools, [], `${c.id}: a no-tool control cannot require a tool`);
  }
  const covered = new Set(ROUTING_CASES.flatMap(c => c.groups));
  assert.deepEqual(GROUPS.map(g => g.id).filter(g => !covered.has(g) && !['experiments', 'studies'].includes(g)), [], 'every user-facing group has a case');
});

test('the harness runs the real loop with stubbed tools and stops at the first data-tool call', async () => {
  const ran = [];
  const tools = ['get_funding', 'get_trades'].map(name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => { ran.push(name); return { real: true }; } }));
  let calls = 0;
  const modelCall = async () => { calls += 1; return calls === 1 ? { content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups: ['perps'], why: 'funding' } } }] } : { content: '', tool_calls: [{ function: { name: 'get_funding', arguments: { symbol: 'BTC' } } }] }; };
  const r = await routeOnce({ question: 'What is BTC funding?', tools, modelCall });
  assert.equal(r.tool, 'get_funding');
  assert.ok(r.groups.includes('perps'));
  assert.deepEqual(ran, [], 'no real handler ran');
  assert.equal(calls, 2, 'the model is not asked again after the pick');
});

test('scoring: group and tool accuracy, and misses grouped into confusion pairs', () => {
  const cases = [{ id: 'a', question: 'q', groups: ['perps'], tools: ['get_funding'] }, { id: 'b', question: 'q', groups: ['perps'], tools: ['get_funding'] }, { id: 'c', question: 'q', groups: ['series'], tools: ['get_series'] }];
  const s = scoreRouting(cases, [{ tool: 'get_funding', groups: ['perps'] }, { tool: 'get_open_interest', groups: ['perps'] }, { tool: 'get_hyperliquid_candles', groups: ['markets'] }]);
  assert.deepEqual([s.group_accuracy, s.tool_accuracy], [0.667, 0.333]);
  assert.deepEqual(s.confusion_pairs.map(p => [p.pair, p.count]), [['get_funding → get_open_interest', 1], ['get_series → get_hyperliquid_candles', 1]]);
});

test('a negative control passes only when the model answers without a data-tool call', async () => {
  const k = ROUTING_CASES.find(c => c.id === 'wallet-concept-only');
  const result = await routeOnce({ question: k.question, tools: [], modelCall: async () => ({ content: 'A replay simulates a strategy on recorded data.', tool_calls: [] }) });
  assert.equal(result.answered_without_tool, true);
  assert.equal(scoreRouting([k], [result]).rows[0].tool_ok, true);
  assert.equal(scoreRouting([k], [{ tool: null, groups: [], error: 'provider unavailable' }]).rows[0].tool_ok, false, 'an error is not a successful no-tool answer');
  assert.equal(scoreRouting([k], [{ tool: 'research_hip4_wallet_maker', chosen_tools: ['research_hip4_wallet_maker'], groups: ['hip4'] }]).rows[0].tool_ok, false);
});

test('a forbidden call in the same batch fails even when the first call is expected', async () => {
  const names = ['get_funding', 'get_trades'];
  const tools = names.map(name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({}) }));
  let calls = 0;
  const modelCall = async () => ++calls === 1 ? { content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups: ['perps'] } } }] } : { content: '', tool_calls: names.map(name => ({ function: { name, arguments: {} } })) };
  const result = await routeOnce({ question: 'Compare funding.', tools, modelCall });
  const scored = scoreRouting([{ id: 'batch', question: 'Compare funding.', groups: ['perps'], tools: ['get_funding'], forbidden_tools: ['get_trades'] }], [result]);
  assert.deepEqual(result.chosen_tools, names);
  assert.equal(scored.rows[0].tool_ok, false);
  assert.deepEqual(scored.forbidden_tool_violations, [{ id: 'batch', tools: ['get_trades'] }]);
});

test('the agent permits every grouped tool it is given, so each group (and all four flow tools) shows in the map it sends', async () => {
  const { runAgentTurn } = await import('../../research/core/local-research-agent.mjs');
  const tools = GROUPS.flatMap(g => g.tools).map(name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({}) }));
  let map = '';
  await runAgentTurn({ question: 'What is moving?', tools, emit: () => {}, modelCall: async ({ messages }) => { map = messages.find(m => m.role === 'system' && String(m.content).startsWith('Tool map.'))?.content ?? ''; return { content: 'Done.', tool_calls: [] }; } });
  for (const g of GROUPS) assert.match(map, new RegExp(`(^|\\n)${g.id} \\(\\d+\\)`), `group ${g.id} is missing from the map: its tools are not permitted`);
  assert.match(map, /(^|\n)flow \(4\)/, 'all four flow tools are permitted');
});

// Hosted arms (build plan S4, 2026-11-26): an MCP client's view of the hosted service, no desk loop. A scripted model
// stands in for the real one; nothing reaches a provider.
const fn = (name, args = {}) => ({ function: { name, arguments: JSON.stringify(args) } });
const listing = names => names.map(name => ({ name, description: `${name} does it.`, inputSchema: { type: 'object', properties: {} } }));

test('as a client, a merged pick is read back to the research tool it runs, with one model call', async () => {
  const seen = [];
  const r = await routeAsClient({
    question: 'What is BTC funding?',
    server: { instructions: 'Market data.', tools: async () => listing(['perp_market', 'market_coins']), meta: new Set(), answer: async () => null, resolve: (name, args) => (name === 'perp_market' && args.view === 'funding' ? 'get_funding' : null) },
    modelCall: async input => { seen.push(input.tools.map(t => t.function.name)); return { content: '', tool_calls: [fn('perp_market', { view: 'funding', symbol: 'BTC' })] }; },
  });
  assert.equal(r.tool, 'get_funding');
  assert.deepEqual(r.chosen_tools, ['get_funding']);
  assert.deepEqual(seen, [['perp_market', 'market_coins']]);
  assert.equal(scoreRouting([{ id: 'f', question: 'q', groups: ['perps'], tools: ['get_funding'] }], [r]).rows[0].tool_ok, true);
});

test('as a client of the starter list, load_tools is answered and the refreshed list is sent before the pick', async () => {
  let loaded = false;
  const lists = [];
  const r = await routeAsClient({
    question: 'What is BTC funding?',
    server: { instructions: '', tools: async () => listing(loaded ? ['load_tools', 'call_tool', 'get_funding'] : ['load_tools', 'call_tool']), meta: new Set(['load_tools']), answer: async name => { loaded = true; return { loaded: [name] }; }, resolve: (name, args) => (name === 'call_tool' ? args.name : name) },
    modelCall: async input => { lists.push(input.tools.map(t => t.function.name)); return lists.length === 1 ? { content: '', tool_calls: [fn('load_tools', { groups: ['perps'] })] } : { content: '', tool_calls: [fn('get_funding', { symbol: 'BTC' })] }; },
  });
  assert.equal(r.tool, 'get_funding');
  assert.deepEqual(lists, [['load_tools', 'call_tool'], ['load_tools', 'call_tool', 'get_funding']]);
});

test('as a client, call_tool resolves to the tool it names, and a plain answer is a no-tool answer', async () => {
  const server = { instructions: '', tools: async () => listing(['call_tool']), meta: new Set(), answer: async () => null, resolve: (name, args) => (name === 'call_tool' ? args.name : name) };
  const viaCaller = await routeAsClient({ question: 'q', server, modelCall: async () => ({ content: '', tool_calls: [fn('call_tool', { name: 'get_trades', arguments: {} })] }) });
  assert.equal(viaCaller.tool, 'get_trades');
  const plain = await routeAsClient({ question: 'What is a replay?', server, modelCall: async () => ({ content: 'A replay re-runs a saved search.', tool_calls: [] }) });
  assert.equal(plain.tool, null);
  assert.equal(plain.answered_without_tool, true);
});

test('only cases the hosted service can answer, and the no-tool controls, are kept', () => {
  const cases = [{ id: 'a', tools: ['get_funding'], groups: [] }, { id: 'b', tools: ['flow_state'], groups: [] }, { id: 'c', tools: [], groups: [], expect_no_tool: true }, { id: 'd', tools: ['get_series', 'get_funding'], groups: [] }];
  assert.deepEqual(casesWithin(cases, new Set(['get_funding'])).map(k => k.id), ['a', 'c', 'd']);
});

test('the hosted surface reads a merged call back to the tool it runs', () => {
  assert.equal(resolveSurfaceCall('perp_market', { view: 'funding' }), 'get_funding');
  assert.equal(resolveSurfaceCall('research_save_experiment', { family: 'forest' }), 'save_forest_experiment');
  assert.equal(resolveSurfaceCall('options_payoff', {}), 'options_payoff');
  assert.equal(resolveSurfaceCall('perp_market', { view: 'nonsense' }), null);
  assert.equal(resolveSurfaceCall('call_tool', { name: 'get_funding' }), null);
});
