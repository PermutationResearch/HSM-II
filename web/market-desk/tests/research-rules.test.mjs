import assert from 'node:assert/strict';
import { RESEARCH_RULES, validResearchRule, matchesResearchRule } from '../research-rules.mjs';
import { buildAgentTools } from '../agent-tools.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';
const rule = RESEARCH_RULES.find(r => r.conditions?.[0].value === 0 && r.conditions[0].op === '<=' && r.conditions[1].value === 1000000 && r.conditions[1].op === '>');
assert.ok(validResearchRule(rule));
assert.equal(matchesResearchRule(rule, { pool_quote_gap_bps: -10, virtual_usd_reserve: 2000000 }), true);
assert.equal(matchesResearchRule(rule, { pool_quote_gap_bps: -10, virtual_usd_reserve: 200000 }), false, 'liquidity is an independent condition');
assert.equal(matchesResearchRule(rule, { pool_quote_gap_bps: -10 }), false, 'missing liquidity is not assumed');
const flowRule = RESEARCH_RULES.find(r => r.conditions?.[1].feature === 'estimated_flow_15m_usd' && r.conditions[1].op === '>');
assert.equal(matchesResearchRule(flowRule, { pool_quote_gap_bps: -100, estimated_flow_15m_usd: 5 }), true);
assert.equal(matchesResearchRule(flowRule, { pool_quote_gap_bps: -100 }), false, 'missing flow is not zero');
const id = RESEARCH_RULES.indexOf(rule), candidate = { id, rule, train: { trades: 12 }, holdout: { trades: 4 } };
const report = { status: 'exploratory', symbol: 'NVDA', coverage: {}, interval: {}, feature_coverage: {}, catalog: [candidate], selection: candidate, baseline: {}, forward: {}, method: { limitations: 'Simulated' } };
const tools = buildAgentTools({ researchReport: () => report });
async function call(name, args = {}) {
  const r = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } }, { tools, serverInfo: { name: 'test', version: '1' } });
  assert.equal(r.result.isError, false); return r.result.structuredContent;
}
assert.deepEqual((await call('find_research_rules')).results[0], candidate);
assert.deepEqual((await call('score_research_rule', { id })).candidate, candidate);
assert.equal((await call('score_research_rule', { id: 99 })).status, 'not_found');
assert.equal((await call('check_research_data')).status, 'exploratory');
console.log('research rules: two-condition matching, missing data and MCP catalog passed');
