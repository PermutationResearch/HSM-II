// The hosted Research MCP (research/hosted-catalog.mjs, research/hosted-mcp-server.mjs; hosted Research MCP plan M1,
// 2026-11-24). Catalog rules and per-request replies run in-process on stand-in tools; the real server is spawned over
// HTTP with the real tool list, and no test calls a data source. Every secret here is a made-up value.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { CLEARED_SOURCES, hostedRefusal, hostedSourceIds, hostedTools } from '../research/hosted-catalog.mjs';
import { createHostedResearchMcp, gatewaySecret, LIST_ALL_UP_TO } from '../research/hosted-mcp-server.mjs';

const SERVER = new URL('../research/hosted-mcp-server.mjs', import.meta.url).pathname;
const SECRET = 'mcp-gateway-secret-not-real-0123456789abcd';
const READ = { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: true };
const tool = (name, annotations = READ) => ({ name, description: `${name} reads it.`, inputSchema: { type: 'object', properties: {}, additionalProperties: false }, annotations, handler: () => ({ tool: name }) });
const rpc = (id, method, params) => ({ jsonrpc: '2.0', id, method, ...(params ? { params } : {}) });

test('only cleared sources are served, and the owner\'s sources can never be cleared', () => {
  assert.deepEqual(hostedSourceIds({}), CLEARED_SOURCES);
  assert.deepEqual(hostedSourceIds({ RESEARCH_HOSTED_SOURCES: ' bitview, dexscreener ,bitview' }), ['bitview', 'dexscreener']);
  assert.throws(() => hostedSourceIds({ RESEARCH_HOSTED_SOURCES: 'bitview,desk-mcp' }), /desk-mcp read the owner's own/);
  assert.throws(() => hostedSourceIds({ RESEARCH_HOSTED_SOURCES: 'no-such-source' }), /unknown source no-such-source/);
});

test('a tool is offered only if it reads, is not the owner\'s, and every source it reads is cleared', () => {
  const sources = ['bitview', 'nasdaq-halts'];
  assert.equal(hostedRefusal(tool('bitcoin_chain_metric'), sources), null);
  assert.equal(hostedRefusal(tool('get_trading_halts'), sources), null);
  assert.equal(hostedRefusal(tool('fomo_tape'), sources), 'owner');
  assert.equal(hostedRefusal(tool('bitcoin_chain_metric', { readOnlyHint: false }), sources), 'writes');
  assert.equal(hostedRefusal({ ...tool('bitcoin_chain_metric'), annotations: undefined }, sources), 'writes', 'no annotations is not a read');
  assert.equal(hostedRefusal(tool('ui_catalog'), sources), 'undeclared');
  assert.equal(hostedRefusal(tool('get_series'), sources), 'unlicensed', 'get_series reads many sources, not all cleared');
  const { offered, left } = hostedTools([tool('bitcoin_chain_metric'), tool('fomo_tape'), tool('get_series'), tool('ui_catalog')], sources);
  assert.deepEqual(offered.map(t => t.name), ['bitcoin_chain_metric']);
  assert.deepEqual(left, { owner: 1, writes: 0, undeclared: 1, unlicensed: 1 });
});

test('the gateway secret is checked and leaves the environment', () => {
  const env = { RESEARCH_MCP_GATEWAY_SECRET: ` ${SECRET} ` };
  assert.equal(gatewaySecret(env), SECRET);
  assert.equal(env.RESEARCH_MCP_GATEWAY_SECRET, undefined);
  assert.throws(() => gatewaySecret({ RESEARCH_MCP_GATEWAY_SECRET: 'short' }), /32 to 128/);
});

test('a short list is sent whole, with no list-change promise, and its tools run', async () => {
  const respond = createHostedResearchMcp({ tools: [tool('bitcoin_chain_metric'), tool('get_trading_halts')] });
  const init = await respond(rpc(1, 'initialize', { protocolVersion: '2025-06-18' }));
  assert.equal(init.result.capabilities.tools.listChanged, false);
  const listed = (await respond(rpc(2, 'tools/list'))).result.tools.map(t => t.name);
  assert.deepEqual(listed, ['bitcoin_chain_metric', 'get_trading_halts']);
  assert.deepEqual((await respond(rpc(3, 'tools/call', { name: 'get_trading_halts', arguments: {} }))).result.structuredContent, { tool: 'get_trading_halts' });
  assert.match((await respond(rpc(4, 'tools/call', { name: 'fomo_tape', arguments: {} }))).error.message, /unknown tool/);
  assert.equal(await respond({ jsonrpc: '2.0', method: 'notifications/initialized' }), null);
});

test('a long list starts from load_tools and call_tool, and one caller\'s loading is not another\'s', async () => {
  // Real tool names, so the tool map knows their groups; the stand-ins only answer with their name.
  const names = ['get_kalshi_book', 'search_kalshi', 'get_kalshi_history', 'search_polymarket', 'get_polymarket_book', 'get_polymarket_price_history',
    'options_open_interest', 'option_chain', 'vol_skew', 'vol_term_structure', 'dvol_history', 'futures_basis', 'thalex_funding', 'get_trades', 'get_funding',
    'get_open_interest', 'get_hyperliquid_candles', 'solana_token', 'protocol_state', 'get_liquidations', 'liquidation_history', 'kraken_spot_volatility',
    'coinbase_spot_volatility', 'bitcoin_chain_metric', 'search_bitcoin_chain_metrics', 'get_trading_halts', 'metric_pools'];
  assert.ok(names.length > LIST_ALL_UP_TO, 'fixture: more than a whole-list');
  const respond = createHostedResearchMcp({ tools: names.map(name => tool(name)) });
  const first = (await respond(rpc(1, 'tools/list'))).result.tools.map(t => t.name);
  assert.ok(first.includes('load_tools') && first.includes('call_tool'), first.join(','));
  assert.ok(first.length < names.length, 'not every tool is listed up front');
  const loaded = await respond(rpc(2, 'tools/call', { name: 'load_tools', arguments: { groups: ['options'] } }));
  assert.equal(loaded.result.isError, false);
  assert.match(loaded.result.structuredContent.note, /cannot update your tool list: run these tools with call_tool/);
  assert.deepEqual((await respond(rpc(3, 'tools/list'))).result.tools.map(t => t.name), first, 'loading changes no one\'s list');
  const viaCaller = await respond(rpc(4, 'tools/call', { name: 'call_tool', arguments: { name: 'vol_skew', arguments: {} } }));
  assert.deepEqual(viaCaller.result.structuredContent, { tool: 'vol_skew' });
});

test('the real service answers only its gateway, lists only cleared lookups, and never offers owner or write tools', async () => {
  const home = mkdtempSync(join(tmpdir(), 'hosted-mcp-'));
  const env = { ...process.env, MARKET_DESK_HOME: home, RESEARCH_HOME: home, RESEARCH_MCP_GATEWAY_SECRET: SECRET, RESEARCH_MCP_PORT: '0', RESEARCH_MCP_HOST: '127.0.0.1' };
  delete env.RESEARCH_HOSTED_SOURCES;
  const child = spawn(process.execPath, [SERVER], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  let output = ''; child.stdout.on('data', c => { output += c; }); child.stderr.on('data', c => { output += c; });
  try {
    let url; for (let i = 0; i < 400 && !url; i++) { url = output.match(/http:\/\/127\.0\.0\.1:\d+\/mcp/)?.[0]; if (!url) await new Promise(r => setTimeout(r, 50)); }
    assert.ok(url, `fixture: the service started: ${output.slice(-400)}`);
    const post = (body, headers = { authorization: `Bearer ${SECRET}` }) => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) });

    assert.equal((await post(rpc(1, 'tools/list'), {})).status, 401);
    assert.equal((await post(rpc(1, 'tools/list'), { authorization: `Bearer ${SECRET.slice(0, -1)}x` })).status, 401);
    assert.equal((await post(rpc(1, 'tools/list'), { authorization: `Bearer ${SECRET}`, origin: 'https://evil.example' })).status, 403);
    assert.equal((await fetch(url, { headers: { authorization: `Bearer ${SECRET}` } })).status, 405);
    assert.equal((await fetch(url.replace('/mcp', '/other'), { method: 'POST', headers: { authorization: `Bearer ${SECRET}` } })).status, 404);

    const listed = (await (await post(rpc(2, 'tools/list'))).json()).result.tools.map(t => t.name).sort();
    assert.deepEqual(listed, ['bitcoin_chain_metric', 'get_trading_halts', 'search_bitcoin_chain_metrics']);
    for (const name of ['fomo_tape', 'greeks_live_rfq', 'get_volatility', 'save_threshold_experiment', 'get_series', 'run_code']) {
      const reply = await (await post(rpc(3, 'tools/call', { name, arguments: {} }))).json();
      assert.ok(reply.error || reply.result?.isError, `${name} is not callable`);
    }
    assert.match(output, /3 tools from 6 cleared sources/);
    assert.equal(output.includes(SECRET), false, 'the secret is not printed');
  } finally {
    child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit');
    rmSync(home, { recursive: true, force: true });
  }
});

test('the service refuses to start on an owner source', async () => {
  const home = mkdtempSync(join(tmpdir(), 'hosted-mcp-'));
  const child = spawn(process.execPath, [SERVER], { env: { ...process.env, MARKET_DESK_HOME: home, RESEARCH_MCP_GATEWAY_SECRET: SECRET, RESEARCH_MCP_PORT: '0', RESEARCH_HOSTED_SOURCES: 'bitview,sextant' }, stdio: ['ignore', 'pipe', 'pipe'] });
  let output = ''; child.stderr.on('data', c => { output += c; });
  // A service that wrongly starts would never exit: give it 15 s, then stop it and fail.
  const stopped = setTimeout(() => child.kill('SIGKILL'), 15_000);
  const [code, signal] = await once(child, 'exit');
  clearTimeout(stopped);
  rmSync(home, { recursive: true, force: true });
  assert.equal(signal, null, 'it exited on its own instead of starting');
  assert.notEqual(code, 0);
  assert.match(output, /sextant read the owner's own machine or accounts/);
});
