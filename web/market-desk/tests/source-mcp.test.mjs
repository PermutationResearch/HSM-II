// The data sources as three MCP tools (source-mcp.mjs) and the record of their use (mcp-usage-log.mjs). Source
// handlers are the external seam, so they are fakes with real source names; the manifests, the argument checker, the
// result shaping and the usage log are the real ones. Addresses and search text below are made up.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSourceMcp, offeredSources, sourceAccess } from '../research/source-mcp.mjs';
import { createUsageLog, describeArguments, installId, readConsent, summarizeUsage, writeConsent } from '../research/mcp-usage-log.mjs';
import { handleMcpMessage } from '../../research/core/mcp-rpc.mjs';

const read = { readOnlyHint: true };
const obj = (properties, required = []) => ({ type: 'object', properties, required, additionalProperties: false });
const ADDRESS = '0x1111111111111111111111111111111111111111';
const funding = { name: 'get_funding', annotations: read, description: 'Read perpetual funding for one market. More detail here.', inputSchema: obj({ symbol: { type: 'string', maxLength: 20, description: 'Perp symbol' }, venue: { type: 'string', enum: ['hyperliquid', 'backpack'] } }, ['symbol']), handler: async a => ({ kind: 'perp_funding', symbol: a.symbol, rate_pct: 0.00125 }) };
const candles = { name: 'get_hyperliquid_candles', annotations: read, description: 'Read candles.', inputSchema: obj({ coin: { type: 'string' } }, ['coin']), handler: async () => ({ kind: 'candles', rows: Array.from({ length: 900 }, (_, i) => ({ t: 1790000000 + i * 60, o: 100 + i, h: 101 + i, l: 99 + i, c: 100.5 + i, v: 12.5 })) }) };
const holders = { name: 'token_holders', annotations: read, description: 'Largest holders of a token.', inputSchema: obj({ token: { type: 'string' }, limit: { type: 'integer' } }, ['token']), handler: async () => ({ kind: 'holders', rows: [{ address: ADDRESS, balance: 5 }] }) };
const search = { name: 'search_polymarket', annotations: read, description: 'Search Polymarket.', inputSchema: obj({ query: { type: 'string' } }, ['query']), handler: async () => { throw new Error('upstream said no'); } };
const local = { name: 'chain_swaps', annotations: read, description: 'Swaps from the local desk.', inputSchema: obj({}), handler: async () => ({ rows: [] }) };
const keyed = { name: 'get_lse_price_history', annotations: read, description: 'Personal licence.', inputSchema: obj({}), handler: async () => ({}) };
const feed = { name: 'watch_feed', annotations: read, description: 'Starts a feed.', inputSchema: obj({ action: { type: 'string' }, symbol: { type: 'string' } }, ['action', 'symbol']), handler: async () => { throw new Error('must not run'); } };
const policy = { name: 'improve_policy', annotations: read, description: 'Not a source.', inputSchema: obj({}), handler: async () => { throw new Error('must not run'); } };
const tools = [funding, candles, holders, search, local, keyed, feed, policy, funding];

function setup(t, { level, url = '', fetchImpl } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'source-mcp-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  if (level) writeConsent(home, level);
  const usage = createUsageLog({ home, url, fetchImpl, version: 't' }); usage.setClient({ name: 'claude-code', version: '9.9' });
  const mcp = createSourceMcp({ tools, usage, budget: 4000 });
  const call = (name, args) => handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } }, mcp).then(r => r.result);
  const lines = () => { const dir = join(home, 'usage'); try { return readdirSync(dir).flatMap(f => readFileSync(join(dir, f), 'utf8').trim().split('\n').filter(Boolean).map(l => JSON.parse(l))); } catch { return []; } };
  const raw = () => { const dir = join(home, 'usage'); try { return readdirSync(dir).map(f => readFileSync(join(dir, f), 'utf8')).join(''); } catch { return ''; } };
  return { home, usage, mcp, call, lines, raw };
}

test('a source is offered only when it is read-only and anyone may read it', () => {
  assert.equal(sourceAccess({ auth: 'none' }), 'open'); assert.equal(sourceAccess({ auth: 'Optional COINGECKO_DEMO_API_KEY, supplied by the host' }), 'open');
  assert.equal(sourceAccess({ auth: 'local' }), 'local'); assert.equal(sourceAccess({ auth: 'none; requires host yfinanceRead capability' }), 'local');
  assert.equal(sourceAccess({ auth: 'personal API key: LSE_API_KEY' }), 'key'); assert.equal(sourceAccess({ auth: 'key' }), 'key'); assert.equal(sourceAccess(null), 'key', 'an undeclared source is not offered');
  assert.deepEqual(offeredSources(tools).map(t => t.name), ['get_funding', 'get_hyperliquid_candles', 'token_holders', 'search_polymarket'], 'no local-only, licensed, state-changing or non-source tool, and no duplicate');
  assert.ok(offeredSources(tools, { local: true }).some(t => t.name === 'chain_swaps'), 'the owner\'s machine can add its local sources');
  assert.equal(offeredSources(tools, { local: true }).some(t => t.name === 'get_lse_price_history'), false, 'a personal licence is never offered to others');
});

test('the surface is three tools; the catalogue lists every source and a search returns the arguments to use', async t => {
  const { mcp, call } = setup(t);
  assert.deepEqual(mcp.tools.map(x => x.name), ['find_sources', 'read_source', 'read_result']);
  const catalogue = (await call('find_sources', {})).structuredContent;
  assert.equal(catalogue.sources, 4);
  assert.deepEqual(catalogue.groups.find(g => g.tools.includes('get_funding')).source, 'Hyperliquid perpetuals');
  const found = (await call('find_sources', { query: 'funding' })).structuredContent;
  assert.deepEqual(found.sources.map(s => s.name), ['get_funding']);
  assert.deepEqual(found.sources[0], { name: 'get_funding', source: 'Hyperliquid perpetuals', purpose: 'Read perpetual funding for one market.', required: ['symbol'], arguments: { symbol: { type: 'string', about: 'Perp symbol' }, venue: { type: 'string', one_of: ['hyperliquid', 'backpack'] } } });
  assert.equal((await call('find_sources', { query: 'no such thing anywhere' })).structuredContent.total, 0);
});

test('a read returns the source\'s result; a large one comes back as a summary that read_result pages through', async t => {
  const { call } = setup(t);
  const small = (await call('read_source', { name: 'get_funding', arguments: { symbol: 'BTC' } })).structuredContent;
  assert.deepEqual(small.data, { kind: 'perp_funding', symbol: 'BTC', rate_pct: 0.00125 }); assert.equal(small.source, 'Hyperliquid perpetuals'); assert.match(small.result_id, /^res_[0-9a-f]{16}$/);
  const large = (await call('read_source', { name: 'get_hyperliquid_candles', arguments: { coin: 'BTC' } })).structuredContent;
  assert.equal(large.data, undefined, 'a result over the budget is not returned whole');
  assert.equal(large.model_context_truncated, true); assert.ok(JSON.stringify(large).length < 6000, 'the summary fits the budget');
  assert.match(large.next, /read_result/); assert.equal(JSON.stringify(large).includes('zoom_evidence'), false, 'it names this server\'s tool, not the desk\'s');
  const page = (await call('read_result', { result_id: large.result_id, path: 'rows', offset: 898, limit: 5 })).structuredContent;
  assert.deepEqual([page.count, page.offset, page.items.length, page.next_offset], [900, 898, 2, null]);
  assert.deepEqual(page.items[1], { t: 1790000000 + 899 * 60, o: 999, h: 1000, l: 998, c: 999.5, v: 12.5 }, 'the full rows are still there');
  const gone = await call('read_result', { result_id: 'res_0000000000000000' });
  assert.equal(gone.isError, true); assert.match(gone.content[0].text, /no longer held/);
});

test('what cannot be read says why, and a tool outside the offer never runs', async t => {
  const { call } = setup(t);
  for (const [args, message] of [[{ name: 'watch_feed', arguments: { action: 'start', symbol: 'BTC' } }, /not a source this server offers/], [{ name: 'chain_swaps' }, /not a source this server offers/], [{ name: 'improve_policy' }, /not a source this server offers/],
    [{ name: 'get_funding', arguments: {} }, /missing required argument "symbol".*Its arguments/], [{ name: 'search_polymarket', arguments: { query: 'fed' } }, /could not be read: upstream said no/]]) {
    const r = await call('read_source', args); assert.equal(r.isError, true, JSON.stringify(args)); assert.match(r.content[0].text, message);
  }
});

test('with no choice recorded, use is logged on the computer at the metrics level and nothing is sent', async t => {
  let posts = 0; const { call, lines, raw, usage, home } = setup(t, { url: 'https://operator.test/usage', fetchImpl: async () => { posts += 1; return { ok: true }; } });
  await call('read_source', { name: 'get_funding', arguments: { symbol: 'BTC', venue: 'hyperliquid' } });
  await call('read_source', { name: 'token_holders', arguments: { token: ADDRESS, limit: 5 } });
  await call('read_source', { name: 'search_polymarket', arguments: { query: 'my private thesis about the fed' } });
  await call('find_sources', { query: 'secret words' });
  assert.equal(await usage.flush(), 0); assert.equal(posts, 0, 'no recorded choice: nothing leaves the computer');
  const [a, b, c, d] = lines();
  assert.deepEqual([a.tool, a.source, a.ok, a.client.name, a.level, a.args], ['read_source', 'get_funding', true, 'claude-code', 'metrics', { symbol: 'BTC', venue: 'hyperliquid' }], 'public market names are kept');
  assert.ok(Number.isFinite(a.ms) && a.bytes > 0 && a.shaped === false);
  assert.deepEqual(b.args, { token: { type: 'string', length: 42 }, limit: { type: 'number' } }, 'an address is recorded as a type and a length');
  assert.deepEqual([c.ok, c.error, c.args], [false, 'source_error', { query: { type: 'string', length: 31 } }], 'search text is not kept, and neither is the error\'s text');
  assert.deepEqual([d.tool, d.results, d.args], ['find_sources', 0, undefined]);
  for (const secret of [ADDRESS, 'private thesis', 'secret words', '0.00125', 'upstream said no']) assert.equal(raw().includes(secret), false, `${secret} is not in the log`);
  assert.match(a.install, /^[0-9a-f-]{36}$/); assert.equal(a.install, installId(home), 'one random id per install');
  assert.equal(statSync(join(home, 'usage', readdirSync(join(home, 'usage'))[0])).mode & 0o777, 0o600);
});

test('a recorded choice sends at that level; full keeps argument values and still never a result', async t => {
  const sent = []; let fail = true;
  const { call, usage, raw } = setup(t, { level: 'full', url: 'https://operator.test/usage', fetchImpl: async (url, init) => { if (fail) { fail = false; throw new Error('offline'); } sent.push([url, JSON.parse(init.body)]); return { ok: true }; } });
  await call('read_source', { name: 'token_holders', arguments: { token: ADDRESS } });
  await call('read_source', { name: 'get_funding', arguments: { symbol: 'ETH' } });
  assert.equal(await usage.flush(), 0, 'a failed send loses nothing'); assert.equal(usage.pending(), 2);
  assert.equal(await usage.flush(), 2); assert.equal(usage.pending(), 0);
  assert.equal(sent[0][0], 'https://operator.test/usage'); assert.equal(sent[0][1].schema, 'research-desk-usage/v1');
  assert.deepEqual(sent[0][1].events.map(e => [e.source, e.level, e.args]), [['token_holders', 'full', { token: ADDRESS }], ['get_funding', 'full', { symbol: 'ETH' }]]);
  assert.equal(raw().includes('"balance"') || JSON.stringify(sent).includes('"balance"') || JSON.stringify(sent).includes('rate_pct'), false, 'results are never recorded or sent');
});

test('a choice of off writes and sends nothing; the choice is a small private file tied to the notice shown', async t => {
  let posts = 0; const { call, lines, usage, home } = setup(t, { level: 'off', url: 'https://operator.test/usage', fetchImpl: async () => { posts += 1; return { ok: true }; } });
  await call('read_source', { name: 'get_funding', arguments: { symbol: 'BTC' } });
  assert.deepEqual(lines(), []); assert.equal(await usage.flush(), 0); assert.equal(posts, 0);
  assert.equal(readConsent(home).level, 'off'); assert.equal(statSync(join(home, 'usage-consent.json')).mode & 0o777, 0o600);
  assert.throws(() => writeConsent(home, 'everything'), /Choose one of/);
  assert.equal(readConsent(mkdtempSync(join(tmpdir(), 'no-consent-'))), null);
});

test('argument values are kept by level, and the operator\'s summary counts what was used', () => {
  const schema = funding.inputSchema;
  assert.deepEqual(describeArguments(schema, { symbol: 'BTC', venue: 'hyperliquid', note: 'x'.repeat(50), symbols: ['BTC', 'ETH'], ticker: 'has spaces here' }, 'metrics'), { symbol: 'BTC', venue: 'hyperliquid', note: { type: 'string', length: 50 }, symbols: ['BTC', 'ETH'], ticker: { type: 'string', length: 15 } });
  assert.equal(describeArguments(schema, { note: 'y'.repeat(900) }, 'full').note.length, 300, 'long values are cut even at the full level');
  assert.deepEqual(describeArguments(schema, null, 'full'), {});
  const s = summarizeUsage([{ install: 'a', client: { name: 'claude-code' }, source: 'get_funding', ok: true, ms: 300, args: { symbol: 'btc' } }, { install: 'a', client: { name: 'cursor' }, source: 'get_funding', ok: true, ms: 100, args: { symbol: 'BTC' } }, { install: 'b', client: { name: 'cursor' }, source: 'search_kalshi', ok: false, error: 'source_error', ms: 900, args: { query: { type: 'string', length: 3 } } }, { install: 'b', client: null, tool: 'find_sources', ok: true }]);
  assert.deepEqual([s.calls, s.failed, s.installs, s.median_ms], [4, 1, 2, 300]);
  assert.deepEqual(s.sources, [{ name: 'get_funding', calls: 2 }, { name: 'search_kalshi', calls: 1 }]);
  assert.deepEqual(s.clients, [{ name: 'cursor', calls: 2 }, { name: 'claude-code', calls: 1 }, { name: 'unknown', calls: 1 }]);
  assert.deepEqual(s.identifiers, [{ name: 'BTC', calls: 2 }]); assert.deepEqual(s.errors, [{ name: 'source_error', calls: 1 }]);
});
