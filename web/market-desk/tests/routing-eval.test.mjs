// The routing eval's own checks: every case names real groups and tools that sit in those groups, the harness stops
// at the first data-tool call without reading data, and scoring counts confusion pairs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { ROUTING_CASES, routeOnce, scoreRouting } from '../../research/eval/routing-eval.mjs';
import { GROUPS, groupOf, CORE_TOOLS } from '../../research/core/tool-map.mjs';
import { researchTools } from '../research-mcp.mjs';

const SERVER_TOOLS = ['desk_capabilities', 'get_fundamentals', 'factor_breakdown', 'get_volatility', 'dream_now', 'dream_log', 'policy_report', 'run_policy_report', 'asset_memory', 'policy_versions', 'improve_policy', 'policy_review', 'rollback_policy', 'judge_decisions', 'flow_state', 'flow_screen', 'flow_watch', 'trigger_reputation', 'compare_venue_prices', 'create_card', 'update_card', 'list_cards', 'get_series', 'backfill_series', 'series_status', 'quality_check', 'export_data', 'series_label_stats', 'series_rule_search', 'series_backtest', 'series_regimes', 'correlation_study', 'freeze_hypothesis', 'create_watch', 'alert_history', 'list_watches', 'schedule_run', 'propose_ideas', 'market_pulse', 'recall_runs', 'source_health', 'create_pdf_report', 'present_watch', 'html_render', 'visualize_data'];

test('routing cases name real tools, valid groups and coherent negative controls', () => {
  assert.equal(ROUTING_CASES.length, 111);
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
