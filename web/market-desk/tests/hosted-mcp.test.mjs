// The hosted Research MCP (research/hosted-catalog.mjs, research/hosted-runs.mjs, research/hosted-mcp-server.mjs;
// hosted Research MCP plan M1 and M3, 2026-11-24). Catalog, run and account rules run in-process on stand-in tools and
// stores; the real service is spawned over HTTP with the real tool list, and no test calls a data source. Every
// secret here is a made-up value.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { SOURCE_MANIFESTS } from '../../research/sources/index.mjs';
import { PUBLIC_SOURCES, hostedRefusal, hostedSourceIds, hostedTools } from '../research/hosted-catalog.mjs';
import { OWNER_SOURCES } from '../research/hosted-desk.mjs';
import { RUN_TOOLS, hostedRunTools } from '../research/hosted-runs.mjs';
import { createHostedAccounts, createHostedResearchMcp, gatewaySecret } from '../research/hosted-mcp-server.mjs';

const SERVER = new URL('../research/hosted-mcp-server.mjs', import.meta.url).pathname;
const SECRET = 'mcp-gateway-secret-not-real-0123456789abcd';
const READ = { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: true };
const WRITE = { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true };
const tool = (name, annotations = READ, handler = () => ({ tool: name })) => ({ name, description: `${name} does it.`, inputSchema: { type: 'object', properties: {}, additionalProperties: true }, annotations, handler });
const rpc = (id, method, params) => ({ jsonrpc: '2.0', id, method, ...(params ? { params } : {}) });
const as = account => ({ headers: { 'x-research-account': account } });

test('every public source is served by default, never the owner\'s, and the list can be narrowed', () => {
  assert.deepEqual([...PUBLIC_SOURCES].sort(), SOURCE_MANIFESTS.map(m => m.id).filter(id => !OWNER_SOURCES.includes(id)).sort());
  assert.equal(PUBLIC_SOURCES.some(id => OWNER_SOURCES.includes(id)), false);
  assert.deepEqual(hostedSourceIds({}), PUBLIC_SOURCES);
  assert.deepEqual(hostedSourceIds({ RESEARCH_HOSTED_SOURCES: ' bitview, dexscreener ,bitview' }), ['bitview', 'dexscreener']);
  assert.throws(() => hostedSourceIds({ RESEARCH_HOSTED_SOURCES: 'bitview,desk-mcp' }), /desk-mcp read the owner's own/);
  assert.throws(() => hostedSourceIds({ RESEARCH_HOSTED_SOURCES: 'no-such-source' }), /unknown source no-such-source/);
});

test('a lookup is offered only if it reads, is not the owner\'s, and every source it reads is served', () => {
  const sources = ['bitview', 'nasdaq-halts'];
  assert.equal(hostedRefusal(tool('bitcoin_chain_metric'), sources), null);
  assert.equal(hostedRefusal(tool('fomo_tape'), sources), 'owner');
  assert.equal(hostedRefusal(tool('bitcoin_chain_metric', WRITE), sources), 'writes');
  assert.equal(hostedRefusal({ ...tool('bitcoin_chain_metric'), annotations: undefined }, sources), 'writes', 'no annotations is not a read');
  assert.equal(hostedRefusal(tool('ui_catalog'), sources), 'undeclared');
  assert.equal(hostedRefusal(tool('get_series'), sources), 'unlisted', 'get_series reads sources not served here');
  const { offered, left } = hostedTools([tool('bitcoin_chain_metric'), tool('fomo_tape'), tool('get_series'), tool('ui_catalog')], sources);
  assert.deepEqual(offered.map(t => t.name), ['bitcoin_chain_metric']);
  assert.deepEqual(left, { owner: 1, writes: 0, undeclared: 1, unlisted: 1 });
});

test('research runs are offered while market-data is served, and a renamed run tool is an error, not a gap', () => {
  const all = Object.keys(RUN_TOOLS).map(name => tool(name, WRITE));
  assert.equal(hostedRunTools(all, ['market-data']).length, Object.keys(RUN_TOOLS).length);
  assert.deepEqual(hostedRunTools(all, ['bitview']), []);
  assert.throws(() => hostedRunTools(all.slice(1), ['market-data']), /no longer have: save_threshold_experiment/);
});

test('the gateway secret is checked and leaves the environment', () => {
  const env = { RESEARCH_MCP_GATEWAY_SECRET: ` ${SECRET} ` };
  assert.equal(gatewaySecret(env), SECRET);
  assert.equal(env.RESEARCH_MCP_GATEWAY_SECRET, undefined);
  assert.throws(() => gatewaySecret({ RESEARCH_MCP_GATEWAY_SECRET: 'short' }), /32 to 128/);
});

// Stand-in stores keyed by the path each account's store is opened at, and a run tool that saves into its own store.
function standIns() {
  const stores = new Map(), opened = [], closed = [];
  const open = ({ dbPath }) => { opened.push(dbPath); const rows = []; stores.set(dbPath, rows); return { rows, close: () => closed.push(dbPath) }; };
  const build = jobs => [
    tool('get_trading_halts'),
    { ...tool('save_threshold_experiment', WRITE, ({ question = '' } = {}) => { jobs.rows.push(question); return { saved: question }; }), inputSchema: { type: 'object', properties: { question: { type: 'string' } }, additionalProperties: false } },
    tool('list_threshold_experiments', WRITE, () => ({ experiments: [...jobs.rows] })),
    ...Object.keys(RUN_TOOLS).filter(n => !['save_threshold_experiment', 'list_threshold_experiments'].includes(n)).map(n => tool(n, WRITE)),
  ];
  return { stores, opened, closed, open, build };
}

test('each account saves into its own store and sees only its own experiments', async () => {
  const s = standIns(), home = '/srv/research';
  const accounts = createHostedAccounts({ home, sourceIds: ['nasdaq-halts', 'market-data'], build: s.build, open: s.open });
  const respond = createHostedResearchMcp({ accounts, classes: {} });
  const call = (account, name, args = {}) => respond(rpc(1, 'tools/call', { name, arguments: args }), as(account));
  await call('alice', 'research_save_experiment', { family: 'threshold', question: 'alice idea' });
  await call('bob', 'research_save_experiment', { family: 'threshold', question: 'bob idea' });
  assert.deepEqual((await call('alice', 'research_list_experiments', { family: 'threshold' })).result.structuredContent, { experiments: ['alice idea'] });
  assert.deepEqual((await call('bob', 'research_list_experiments', { family: 'threshold' })).result.structuredContent, { experiments: ['bob idea'] });
  assert.deepEqual(s.opened, [join(home, 'accounts', 'alice', 'research.sqlite'), join(home, 'accounts', 'bob', 'research.sqlite')]);
});

test('a merged research tool saves through this service with no tool run by name, and an account id must be a plain name', async () => {
  const s = standIns();
  const accounts = createHostedAccounts({ home: '/srv/research', sourceIds: ['nasdaq-halts', 'market-data'], build: s.build, open: s.open });
  const respond = createHostedResearchMcp({ accounts, classes: { research_save_experiment: 'run' } });
  const saved = await respond(rpc(2, 'tools/call', { name: 'research_save_experiment', arguments: { family: 'threshold', question: 'q' } }), as('carol'));
  assert.deepEqual(saved.result.structuredContent, { saved: 'q' });
  const names = (await respond(rpc(5, 'tools/list'), as('carol'))).result.tools.map(t => t.name);
  assert.ok(names.includes('news_and_events') && !names.includes('call_tool') && !names.includes('load_tools'), names.join(' '));
  assert.match((await respond(rpc(6, 'tools/call', { name: 'call_tool', arguments: { name: 'save_threshold_experiment' } }), as('carol'))).error.message, /unknown tool "call_tool"/);
  for (const bad of ['', '../etc', 'a/b', 'x'.repeat(65)]) {
    const reply = await respond(rpc(3, 'tools/list'), as(bad));
    assert.match(reply.error?.message ?? '', /only for an account/, JSON.stringify(bad));
  }
  assert.equal(s.opened.length, 1, 'no store is opened for a refused account');
  assert.deepEqual((await respond(rpc(4, 'research/tool_classes'), {})).result, { classes: { research_save_experiment: 'run' } });
});

test('accounts share one set of public-source clients, so a lookup another account just made is not fetched again', async () => {
  // Every account's calls leave from one server address: a client per account would multiply upstream requests and
  // keep a rate pacer that cannot see the other accounts. fetch is replaced, so no data source is reached.
  const home = mkdtempSync(join(tmpdir(), 'hosted-shared-')), real = globalThis.fetch, fetched = [];
  globalThis.fetch = async url => {
    fetched.push(String(url));
    return new Response(JSON.stringify({ bitcoin: { usd: 1, usd_market_cap: 1, usd_24h_vol: 1, usd_24h_change: 0, last_updated_at: 1 } }), { status: 200, headers: { 'content-type': 'application/json' } });
  };
  const accounts = createHostedAccounts({ home, sourceIds: PUBLIC_SOURCES });
  try {
    for (const account of ['alice', 'bob']) {
      const quotes = accounts.forAccount(account).offered.find(t => t.name === 'get_coingecko_quotes');
      await quotes.handler({ ids: ['bitcoin'] });
    }
    assert.equal(fetched.filter(u => u.includes('coingecko.com')).length, 1, 'bob\'s lookup is answered from the reply alice\'s fetched');
  } finally {
    globalThis.fetch = real;
    await accounts.close();
    rmSync(home, { recursive: true, force: true });
  }
});

test('a tool that starts and stops things by an action argument is not a hosted lookup', () => {
  // watch_feed holds a live feed inside its source client, which every account shares; offered, one account could
  // read or stop another's feed.
  const feed = { ...tool('watch_feed'), inputSchema: { type: 'object', properties: { action: { type: 'string', enum: ['start', 'read', 'stop'] } }, required: ['action'] } };
  assert.equal(hostedRefusal(feed, PUBLIC_SOURCES), 'writes');
});

test('past the open-account limit the least recently used store is closed', async () => {
  const s = standIns();
  const accounts = createHostedAccounts({ home: '/h', sourceIds: ['market-data'], build: s.build, open: s.open, limit: 2 });
  accounts.forAccount('a'); accounts.forAccount('b'); accounts.forAccount('a'); accounts.forAccount('c');
  assert.deepEqual(s.closed, [join('/h', 'accounts', 'b', 'research.sqlite')]);
  assert.equal(accounts.open(), 2);
  // The id names a folder: anything but a plain name is refused before a store is opened.
  for (const bad of ['../x', 'a/b', ''])
    assert.throws(() => accounts.forAccount(bad), /unknown account/, JSON.stringify(bad));
  assert.equal(s.opened.length, 3);
});

test('the real service answers only its gateway and an account, offers lookups and runs, and never owner tools', async () => {
  const home = mkdtempSync(join(tmpdir(), 'hosted-mcp-'));
  const env = { ...process.env, MARKET_DESK_HOME: home, RESEARCH_HOME: home, RESEARCH_MCP_GATEWAY_SECRET: SECRET, RESEARCH_MCP_PORT: '0', RESEARCH_MCP_HOST: '127.0.0.1' };
  delete env.RESEARCH_HOSTED_SOURCES;
  const child = spawn(process.execPath, [SERVER], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  let output = ''; child.stdout.on('data', c => { output += c; }); child.stderr.on('data', c => { output += c; });
  try {
    let url; for (let i = 0; i < 400 && !url; i++) { url = output.match(/http:\/\/127\.0\.0\.1:\d+\/mcp/)?.[0]; if (!url) await new Promise(r => setTimeout(r, 50)); }
    assert.ok(url, `fixture: the service started: ${output.slice(-400)}`);
    const post = (body, headers = { authorization: `Bearer ${SECRET}`, 'x-research-account': 'acct_one' }) => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) });

    assert.equal((await post(rpc(1, 'tools/list'), {})).status, 401);
    assert.equal((await post(rpc(1, 'tools/list'), { authorization: `Bearer ${SECRET}`, origin: 'https://evil.example' })).status, 403);
    assert.match((await (await post(rpc(1, 'tools/list'), { authorization: `Bearer ${SECRET}` })).json()).error.message, /only for an account/);

    const tools = (await (await post(rpc(2, 'tools/list'))).json()).result.tools, listed = tools.map(t => t.name);
    assert.ok(listed.length >= 30 && listed.length <= 40, `${listed.length} merged tools`);
    assert.ok(!listed.includes('load_tools') && !listed.includes('call_tool'), 'no tool loads or runs other tools');
    assert.ok(tools.every(t => t.title && typeof t.annotations?.readOnlyHint === 'boolean'), 'every tool has a title and a read/write label');
    const classes = (await (await post(rpc(3, 'research/tool_classes'), { authorization: `Bearer ${SECRET}` })).json()).result.classes;
    assert.deepEqual(Object.keys(classes).sort(), [...listed].sort());
    assert.equal(classes.news_and_events, 'lookup');
    assert.equal(classes.research_save_experiment, 'run');
    assert.equal(classes.research_list_experiments, 'free');
    const list = await (await post(rpc(4, 'tools/call', { name: 'research_list_experiments', arguments: { family: 'threshold' } }))).json();
    assert.equal(list.result.isError, false, JSON.stringify(list).slice(0, 300));
    assert.ok(existsSync(join(home, 'accounts', 'acct_one', 'research.sqlite')), 'the account got its own store');
    assert.match(output, /\d+ tools over \d+ lookups and \d+ research-run tools from \d+ sources/);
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
