// The stdio research MCP lists a starter set, load_tools brings the rest in by group, and every tool stays callable.
// Driven over the real stdio server (research-mcp.mjs) with raw JSON-RPC lines, as an MCP client sees it.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { researchTools } from '../research-mcp.mjs';

const STARTER = ['call_tool', 'earnings_calendar', 'get_funding', 'get_hyperliquid_candles', 'get_macro_board', 'list_data_catalog', 'load_tools', 'open_research_workspace', 'option_chain', 'options_payoff', 'protocol_state', 'search_polymarket', 'top_prediction_markets'];
const STARTER_BYTES_CEILING = 13_500; // measured 12,946 bytes for the tools array on 2026-11-23, call_tool included

function startServer(t, env = {}) {
  const home = mkdtempSync(join(tmpdir(), 'research-mcp-starter-'));
  const child = spawn(process.execPath, ['research-mcp.mjs'], { cwd: fileURLToPath(new URL('..', import.meta.url)), env: { ...process.env, MARKET_DESK_HOME: home, MARKET_DESK_RESEARCH_STORE: join(home, 'unused'), ...env }, stdio: ['pipe', 'pipe', 'inherit'] });
  t.after(() => { child.kill(); rmSync(home, { recursive: true, force: true }); });
  const lines = [], waiters = [];
  let buffer = '', next = 1;
  child.stdout.on('data', chunk => {
    buffer += chunk;
    for (let i; (i = buffer.indexOf('\n')) >= 0; buffer = buffer.slice(i + 1)) { lines.push({ text: buffer.slice(0, i), message: JSON.parse(buffer.slice(0, i)) }); waiters.splice(0).forEach(wake => wake()); }
  });
  const waitFor = async match => { for (;;) { const hit = lines.find(l => match(l.message)); if (hit) return hit; await new Promise(wake => waiters.push(wake)); } };
  const rpc = async (method, params = {}) => { const id = next++; child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n'); return waitFor(m => m.id === id); };
  const call = async (name, args = {}) => (await rpc('tools/call', { name, arguments: args })).message;
  const notifications = () => lines.filter(l => l.message.method === 'notifications/tools/list_changed').length;
  return { rpc, call, notifications };
}
const names = list => list.message.result.tools.map(tool => tool.name).sort();
const lastLine = tool => tool.description.split('\n').at(-1);

test('a client starts with the starter set, each tool carrying a one-line hint, within the byte ceiling', async t => {
  const { rpc } = startServer(t);
  const init = await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'starter-test', version: '1' } });
  assert.equal(init.message.result.capabilities.tools.listChanged, true, 'the server announces that its tool list changes');
  assert.match(init.message.result.instructions, /load_tools/);
  const list = await rpc('tools/list');
  assert.deepEqual(names(list), STARTER);
  for (const tool of list.message.result.tools) assert.match(lastLine(tool), /^Use (for|to|when) .+\. Pass .+/, `${tool.name} has a hint`);
  assert.ok(Buffer.byteLength(JSON.stringify(list.message.result.tools)) < STARTER_BYTES_CEILING, 'starter list stays small');
});

test('an unlisted tool is callable by name, and load_tools lists its group and notifies the client', async t => {
  const { rpc, call, notifications } = startServer(t);
  await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'starter-test', version: '1' } });
  assert.ok(!names(await rpc('tools/list')).includes('list_threshold_experiments'));
  assert.equal((await call('list_threshold_experiments')).result.isError, false, 'listing is not permission');
  const refused = await call('load_tools', { groups: ['no_such_group'] });
  assert.ok(refused.error, 'an unknown group is refused');
  await rpc('ping');
  assert.equal(notifications(), 0, 'a refused load changes nothing');
  const loaded = await call('load_tools', { groups: ['experiments'], why: 'saved threshold studies' });
  assert.equal(loaded.result.isError, false);
  const group = loaded.result.structuredContent.loaded[0];
  assert.equal(group.id, 'experiments');
  assert.ok(group.ask && group.tools.some(line => line.startsWith('list_threshold_experiments: ') && line.endsWith(' Pass nothing.')), 'the reply gives the group scope and tool lines with what to pass');
  const after = await rpc('tools/list');
  assert.equal(notifications(), 1, 'one list_changed notification follows the load, before the next reply');
  const experiment = after.message.result.tools.find(tool => tool.name === 'list_threshold_experiments');
  assert.ok(experiment, 'the loaded group is listed');
  assert.equal(lastLine(experiment), 'Use for saved experiments questions. Pass nothing.');
  for (const tool of after.message.result.tools) assert.match(lastLine(tool), /^Use (for|to|when) .+\. (Pass|No argument)/, `${tool.name} has a hint`);
});

test('call_tool runs an unlisted tool with its argument check, for a client that never refreshes its list', async t => {
  const { rpc, call, notifications } = startServer(t);
  await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'codex-mcp-client', version: '0.163.0' } });
  assert.ok(!names(await rpc('tools/list')).includes('list_threshold_experiments'));
  const ran = await call('call_tool', { name: 'list_threshold_experiments', arguments: {} });
  assert.equal(ran.result.isError, false);
  assert.deepEqual(ran.result.structuredContent, { experiments: [] }, 'the reply is the tool\'s own reply');
  const unknown = await call('call_tool', { name: 'no_such_tool' });
  assert.equal(unknown.result.isError, true);
  assert.match(unknown.result.content[0].text, /unknown tool "no_such_tool"; call load_tools/);
  assert.equal((await call('call_tool', { name: 'call_tool', arguments: { name: 'get_macro_board' } })).result.isError, true, 'call_tool does not run itself');
  const write = await call('call_tool', { name: 'save_threshold_experiment', arguments: {} });
  assert.equal(write.result.isError, true);
  assert.match(write.result.content[0].text, /saves or changes research state, so call_tool will not run it/, 'a tool that changes state keeps its client approval step');
  const listed = (await rpc('tools/list')).message.result.tools.find(tool => tool.name === 'call_tool');
  assert.equal(listed.annotations.readOnlyHint, true, 'call_tool is honestly read-only, so a client can run it without asking');
  const bad = await call('call_tool', { name: 'protocol_state', arguments: { protocol: 'aave' } });
  assert.equal(bad.result.isError, true);
  assert.match(bad.result.content[0].text, /missing required argument "name"\. Pass name \(string\)\./, 'a bad call says what to pass');
  await rpc('ping');
  assert.equal(notifications(), 0, 'running a tool does not change the list');
});

test('loading every group lists every tool, and RESEARCH_MCP_TOOLS=all lists them all at once', async t => {
  const all = researchTools({}, {}).map(tool => tool.name).sort();
  const { rpc, call } = startServer(t);
  await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'starter-test', version: '1' } });
  const loader = (await rpc('tools/list')).message.result.tools.find(tool => tool.name === 'load_tools');
  const groups = loader.inputSchema.properties.groups.items.enum;
  for (let i = 0; i < groups.length; i += 2) assert.equal((await call('load_tools', { groups: groups.slice(i, i + 2) })).result.isError, false);
  assert.deepEqual(names(await rpc('tools/list')).filter(name => !['load_tools', 'call_tool'].includes(name)), all);
  const everything = startServer(t, { RESEARCH_MCP_TOOLS: 'all' });
  const listed = await everything.rpc('tools/list');
  assert.deepEqual(names(listed), all);
  for (const tool of listed.message.result.tools) assert.match(lastLine(tool), /^Use (for|to|when) .+\. (Pass|No argument)/, `${tool.name} has a hint`);
});
