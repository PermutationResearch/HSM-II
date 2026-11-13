// The tool map: every tool sits in exactly one group, the map stays small, and a turn shows the model only the core
// tools, the loader and the groups it loaded, while permission stays exactly as it was. The model is scripted.
import test from 'node:test';
import assert from 'node:assert/strict';
import { CORE_TOOLS, GROUPS, MAX_GROUPS_PER_LOAD, groupOf, mapText } from '../../research/core/tool-map.mjs';
import { researchTools } from '../research-mcp.mjs';
import { runAgentTurn } from '../../research/core/local-research-agent.mjs';

// Tools the workspace server and the agent add beside researchTools().
const SERVER_TOOLS = ['desk_capabilities', 'get_fundamentals', 'factor_breakdown', 'get_volatility', 'dream_now', 'dream_log', 'policy_report', 'run_policy_report', 'asset_memory', 'policy_versions', 'improve_policy', 'policy_review', 'rollback_policy', 'judge_decisions', 'flow_state', 'flow_screen', 'flow_watch', 'trigger_reputation', 'research_tool_latency', 'html_render', 'visualize_data', 'create_pdf_report', 'compare_venue_prices', 'create_card', 'update_card', 'list_cards',
  'research_memory_zoom', 'research_memory_recover', 'research_memory_read_message', 'research_memory_threads', 'research_context_files', 'present_evidence_visual', 'inspect_turn_evidence',
  'get_series', 'backfill_series', 'series_status', 'quality_check', 'export_data', 'job_status', 'cancel_job',
  'series_label_stats', 'series_score_rule', 'series_rule_search', 'series_backtest', 'series_regimes', 'correlation_study', 'freeze_hypothesis', 'grade_hypothesis', 'list_hypotheses',
  'create_watch', 'list_watches', 'watch_status', 'alert_history', 'stop_watch', 'schedule_run', 'stop_schedule', 'propose_ideas', 'idea_card', 'track_idea', 'decay_check', 'list_ideas', 'close_idea', 'market_pulse',
  'recall_runs', 'pin_evidence', 'list_pins', 'read_pin', 'unpin', 'desk_state', 'launcher_search', 'load_playbook', 'source_health', 'run_code', 'remove_card', 'move_card', 'list_dashboards', 'publish_dashboard', 'zoom_evidence', 'handoff_packet', 'packet_job', 'present_watch'];

// Tools the MCP shell serves to other clients but the chat model never sees (2026-11-11): the renderer catalog is a
// CLI and UI reference; in chat the model decides the cut and the engine picks the kind. They have no group.
const MCP_ONLY = ['ui_catalog'];

test('every tool sits in exactly one group (or the core), the registry names no missing tool, and the map stays small', () => {
  const names = [...researchTools({}, {}).map(t => t.name), ...SERVER_TOOLS].filter(n => !MCP_ONLY.includes(n));
  const homes = n => GROUPS.filter(g => g.tools.includes(n)).length + (CORE_TOOLS.includes(n) ? 1 : 0);
  assert.deepEqual(names.filter(n => homes(n) !== 1), [], 'tools without exactly one home');
  assert.deepEqual(GROUPS.flatMap(g => g.tools).filter(n => !names.includes(n)), [], 'registry entries that are not tools');
  for (const g of GROUPS) for (const k of g.key) assert.equal(groupOf(k), g.id, `${k} is a key tool of ${g.id} and must be in it`);
  const text = mapText(names);
  // A budget, not a hope: 300 characters of header plus 400 per group line. It was a flat 4,500 for ten groups; the
  // 2026-11-08 capability build adds groups, so the cap scales with them and still binds each line's length.
  const budget = 300 + 400 * GROUPS.length;
  assert.ok(text.length <= budget, `the map is ${text.length} characters; keep it under ${budget}`);
  for (const line of text.split('\n').slice(1)) assert.ok(line.length <= 500, `one group line is ${line.length} characters: ${line.slice(0, 40)}`);
  for (const g of GROUPS) assert.match(text, new RegExp(`^${g.id} \\(\\d+\\) — `, 'm'));
});

test('an MCP-only tool is served by the MCP shell, sits in no group and is never offered to the chat model', async () => {
  const served = researchTools({}, {}).map(t => t.name), offered = [];
  for (const n of MCP_ONLY) {
    assert.ok(served.includes(n), `fixture: the MCP shell serves ${n}`);
    assert.equal(groupOf(n), null, `${n} has no chat group`);
  }
  const mcpOnly = MCP_ONLY.map(name => ({ name, description: `${name}.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({}) }));
  const macro = { name: 'get_macro_board', description: 'Macro.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({}) };
  const script = [{ content: '', tool_calls: [{ function: { name: 'load_tools', arguments: { groups: ['present'], why: 'w' } } }] }];
  await runAgentTurn({ question: 'Which renderers can draw this?', tools: [macro, ...mcpOnly], emit: () => {}, modelCall: async ({ tools }) => { offered.push(...tools.map(t => t.function.name)); return script.shift() ?? { content: 'Done.' }; } });
  assert.ok(offered.length, 'fixture: the model was called');
  assert.deepEqual(MCP_ONLY.filter(n => offered.includes(n)), [], 'no MCP-only tool reaches the chat model');
});

const ran = [];
const tool = (name, result = { ok: name }) => ({ name, description: `${name} tool. Second sentence.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: async () => { ran.push(name); return result; } });
const TOOLS = ['get_macro_board', 'check_data', 'list_data_catalog', 'research_market_pulse', 'set_workspace_signal_retired', 'research_memory_threads', 'search_polymarket'].map(n => tool(n));

async function turn(question, script) {
  const seen = [], events = [];
  let step = 0;
  await runAgentTurn({ question, tools: TOOLS, emit: e => events.push(e), modelCall: async ({ tools }) => { seen.push(tools.map(t => t.function.name)); return script[step++] ?? { content: 'Done.' }; } });
  return { seen, events, routes: events.filter(e => e.type === 'route') };
}
const call = (name, args = {}) => ({ content: '', tool_calls: [{ function: { name, arguments: args } }] });

test('without a playbook the model sees the core tools and the loader, loads a group, and sees it from the next step', async () => {
  const { seen, routes } = await turn('Explain the market mood today', [call('load_tools', { groups: ['markets'], why: 'the person asks about live prices' }), call('get_macro_board'), { content: 'Done.' }]);
  assert.ok(!seen[0].includes('get_macro_board'), 'no data tool schema before a group is loaded');
  assert.ok(seen[0].includes('load_tools') && seen[0].includes('research_memory_threads'));
  assert.ok(seen[1].includes('get_macro_board'), 'the loaded group is shown on the next step');
  assert.ok(!seen[1].includes('check_data'), 'other groups stay hidden');
  assert.deepEqual(routes.map(r => [r.path, r.groups]), [['map', []], ['map', ['markets']]]);
  assert.equal(routes[1].why, 'the person asks about live prices');
});

test('a playbook loads its groups up front, so a known question needs no loader step', async () => {
  const { seen, routes } = await turn('Is there enough NVDA data to test this?', [call('check_data', { metrics: ['trenches:x'] }), { content: 'Done.' }]);
  assert.ok(seen[0].includes('check_data') && seen[0].includes('list_data_catalog'), 'the data_check playbook loads the catalog group');
  assert.deepEqual(routes[0], { type: 'route', path: 'playbook', groups: ['catalog'], why: 'playbook data_check' });
});

test('a call to a tool whose group is not loaded still runs and loads that group; a tool outside permission is still refused', async () => {
  const { events, routes } = await turn('Explain the market mood today', [call('get_macro_board'), call('set_workspace_signal_retired', { id: 'x' }), { content: 'Done.' }]);
  assert.deepEqual(routes.at(-1), { type: 'route', path: 'implicit', groups: ['markets'], why: 'called get_macro_board before loading its group' }, 'logged, so a rising implicit rate shows the map is missing something');
  assert.ok(events.some(e => e.type === 'tool_progress' && e.tool === 'get_macro_board'), 'the call ran');
  assert.ok(ran.includes('get_macro_board'));
  assert.ok(!ran.includes('set_workspace_signal_retired'), 'retiring a signal was not asked for, so the map does not make it callable');
  assert.ok(!routes.some(r => r.groups.includes('workspace')), 'naming a tool outside permission does not load its group');
});

test('the loader takes at most two new groups at a time and reports unknown ones', async () => {
  const { seen, events } = await turn('Explain the market mood today', [call('load_tools', { groups: ['markets', 'catalog', 'workspace', 'nope'], why: 'broad' }), { content: 'Done.' }]);
  const loaded = events.filter(e => e.type === 'route' && e.path === 'map').at(-1).groups;
  assert.equal(loaded.length, MAX_GROUPS_PER_LOAD);
  assert.deepEqual(loaded, ['markets', 'catalog']);
  assert.ok(seen[1].includes('get_macro_board') && seen[1].includes('check_data') && !seen[1].includes('research_market_pulse'));
});
