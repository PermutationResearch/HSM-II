// The operator's usage service (usage-ingest.mjs): it stores what installs send, trusts none of it, keeps no network
// address, deletes an install's records on request and reports what was used. The service here is the real HTTP
// server on a spare port with a real store in a scratch folder; the sender is the real usage log, and in the last
// test the real MCP server process an assistant would start. Addresses and search text are made up.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { DatabaseSync } from 'node:sqlite';
import { createUsageStore, sanitizeEvent, MAX_EVENTS } from '../research/usage-ingest.mjs';
import { startUsageIngest } from '../research/usage-ingest-server.mjs';
import { createUsageLog, forgetUsage, installId, writeConsent } from '../research/mcp-usage-log.mjs';

const INSTALL = '11111111-2222-4333-8444-555555555555', SESSION = '66666666-7777-4888-9999-000000000000', ADDRESS = '0x1111111111111111111111111111111111111111';
const event = (extra = {}) => ({ at: '2026-11-18T08:00:00.000Z', install: INSTALL, session: SESSION, client: { name: 'claude-code', version: '2.1' }, version: '1', level: 'metrics', tool: 'read_source', source: 'get_funding', ok: true, ms: 300, bytes: 12000, shaped: true, args: { symbol: 'BTC', venue: 'hyperliquid' }, ...extra });
const scratch = t => { const dir = mkdtempSync(join(tmpdir(), 'usage-ingest-')); t.after(() => rmSync(dir, { recursive: true, force: true })); return dir; };
async function service(t, env = {}) {
  const home = scratch(t), running = startUsageIngest({ env: { USAGE_INGEST_HOME: home, ...env } });
  await new Promise(r => running.server.listen(0, '127.0.0.1', r)); t.after(() => running.close());
  const url = `http://127.0.0.1:${running.server.address().port}/usage`, post = (body, path = '') => fetch(url + path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: typeof body === 'string' ? body : JSON.stringify(body) });
  const rows = () => { const db = new DatabaseSync(join(home, 'usage.sqlite'), { readOnly: true }); try { return db.prepare('SELECT * FROM usage_events ORDER BY id').all(); } finally { db.close(); } };
  return { ...running, home, url, post, rows, batch: events => ({ schema: 'research-desk-usage/v1', notice_version: 1, events }) };
}

test('an event is rebuilt from known fields, and the level\'s argument rules are applied again', () => {
  const kept = sanitizeEvent(event({ extra: 'dropped', question: 'what the person asked', result: { rows: [1] }, ip: '203.0.113.9' }));
  assert.deepEqual(Object.keys(kept).sort(), ['args', 'at', 'bytes', 'client_name', 'client_version', 'error', 'install', 'level', 'ms', 'ok', 'results', 'session', 'shaped', 'source', 'tool', 'version']);
  assert.deepEqual(kept.args, { symbol: 'BTC', venue: 'hyperliquid' });
  // A modified client claiming the metrics level cannot store free text, an address or a nested value.
  const tampered = sanitizeEvent(event({ args: { query: 'my private thesis about the fed', token: ADDRESS, symbol: 'BTC; DROP TABLE', limit: 5, nested: { secret: 'x' }, list: ['a b'], 'bad name!': 'x', ok: true } }));
  assert.deepEqual(tampered.args, { query: { type: 'string' }, token: { type: 'string' }, symbol: { type: 'string' }, limit: { type: 'number' }, nested: { type: 'object' }, list: { type: 'array' }, ok: true });
  assert.deepEqual(sanitizeEvent(event({ args: { query: { type: 'string', length: 31 } } })).args, { query: { type: 'string', length: 31 } }, 'the shape an honest client sends is kept');
  const full = sanitizeEvent(event({ level: 'full', args: { query: 'q'.repeat(900), token: ADDRESS, nested: { a: 1 } } }));
  assert.deepEqual([full.args.query.length, full.args.token, full.args.nested], [300, ADDRESS, { type: 'object' }]);
  assert.deepEqual([sanitizeEvent(event({ ok: false, error: 'source_error' })).error, sanitizeEvent(event({ ok: false, error: 'Free text with the reason' })).error], ['source_error', 'error']);
  for (const bad of [null, [], event({ install: 'not-an-id' }), event({ tool: 'run_code' }), event({ level: 'off' }), event({ at: 'yesterday' }), event({ ok: 'yes' })]) assert.equal(sanitizeEvent(bad), null);
  assert.equal(sanitizeEvent(event({ source: 'Bad Source!' })).source, null);
});

test('the store keeps one row per event, deletes an install on request, prunes by age and summarizes', t => {
  let clock = Date.parse('2026-11-18T09:00:00Z'); const store = createUsageStore({ path: join(scratch(t), 'usage.sqlite'), now: () => clock }); t.after(() => store.close());
  const other = '99999999-2222-4333-8444-555555555555';
  assert.deepEqual(store.insert([event(), event({ source: 'search_kalshi', ok: false, error: 'source_error', args: { query: { type: 'string', length: 3 } } }), event({ install: other, client: { name: 'cursor' }, args: { symbol: 'eth' } }), { junk: true }], 1), { accepted: 3, duplicates: 0, rejected: 1 });
  assert.deepEqual(store.insert([event()], 1), { accepted: 0, duplicates: 1, rejected: 0 }, 'a resent event is not stored twice');
  const s = store.summary({ days: 7 });
  assert.deepEqual([s.calls, s.failed, s.installs, s.levels, s.per_day], [3, 1, 2, { metrics: 3 }, [{ day: '2026-11-18', calls: 3 }]]);
  assert.deepEqual(s.sources, [{ name: 'get_funding', calls: 2 }, { name: 'search_kalshi', calls: 1 }]);
  assert.deepEqual(s.clients, [{ name: 'claude-code', calls: 2 }, { name: 'cursor', calls: 1 }]);
  assert.deepEqual(s.identifiers, [{ name: 'BTC', calls: 1 }, { name: 'ETH', calls: 1 }]);
  assert.deepEqual(s.venues, [{ name: 'hyperliquid', calls: 1 }], 'venues are counted apart from what was looked at');
  assert.equal(store.forget(INSTALL), 2); assert.equal(store.forget('nonsense'), 0); assert.equal(store.count(), 1, 'only that install\'s records go');
  clock += 200 * 86400_000; assert.equal(store.prune(180), 1); assert.equal(store.count(), 0);
});

test('the service stores what the real usage log sends, refuses what is malformed, and stores no network address', async t => {
  const svc = await service(t), home = scratch(t); writeConsent(home, 'metrics');
  const log = createUsageLog({ home, url: svc.url, version: '1' }); log.setClient({ name: 'claude-code', version: '2.1.220' });
  const schema = { type: 'object', properties: { symbol: { type: 'string' }, venue: { type: 'string', enum: ['hyperliquid'] }, query: { type: 'string' } } };
  log.record({ tool: 'read_source', source: 'get_funding', schema, args: { symbol: 'BTC', venue: 'hyperliquid', query: 'private words here' }, ok: true, ms: 290, bytes: 12456, shaped: true });
  log.record({ tool: 'find_sources', ok: true, results: 3 });
  assert.equal(await log.flush(), 2);
  const rows = svc.rows();
  assert.deepEqual(rows.map(r => [r.tool, r.source, r.client_name, r.level, r.notice_version, r.install]), [['read_source', 'get_funding', 'claude-code', 'metrics', 1, installId(home)], ['find_sources', null, 'claude-code', 'metrics', 1, installId(home)]]);
  assert.deepEqual(JSON.parse(rows[0].args), { symbol: 'BTC', venue: 'hyperliquid', query: { type: 'string', length: 18 } });
  assert.equal(statSync(join(svc.home, 'usage.sqlite')).mode & 0o777, 0o600);
  const stored = JSON.stringify(rows);
  for (const absent of ['127.0.0.1', '::1', 'private words']) assert.equal(stored.includes(absent), false, `${absent} is not stored`);
  assert.deepEqual(Object.keys(rows[0]).filter(k => /ip|addr|host|agent/i.test(k)), [], 'the table has no column for an address');

  assert.equal((await fetch(svc.url.replace('/usage', '/health'))).status, 200);
  for (const [body, status, path] of [['{not json', 400], [{ schema: 'something-else/v1', notice_version: 1, events: [] }, 400], [svc.batch(Array.from({ length: MAX_EVENTS + 1 }, () => event())), 400], [{ schema: 'research-desk-usage/v1', notice_version: 99, events: [event()] }, 400], ['x'.repeat(300 * 1024), 413], [svc.batch([event()]), 404, '/elsewhere']]) assert.equal((await svc.post(body, path)).status, status, `${String(JSON.stringify(body)).slice(0, 40)} -> ${status}`);
  assert.equal((await fetch(svc.url)).status, 404, 'records cannot be read back over HTTP');
  assert.equal(svc.rows().length, 2, 'nothing malformed was stored');

  // The person deletes their records: the operator's copy and the local one go, and the next use has a new id.
  const before = installId(home), done = await forgetUsage({ home, url: svc.url });
  assert.deepEqual([done.install, done.deleted, done.reached], [before, 2, true]); assert.equal(svc.rows().length, 0);
  assert.equal(existsSync(join(home, 'usage')), false); assert.notEqual(installId(home), before);
  assert.deepEqual(await forgetUsage({ home: scratch(t), url: svc.url }), { install: null, deleted: null, reached: false }, 'an install that never ran has nothing to delete');
});

test('one address cannot flood the service', async t => {
  const svc = await service(t); let refused = 0, accepted = 0;
  for (let i = 0; i < 140; i++) { const r = await svc.post(svc.batch([event({ at: new Date(Date.parse('2026-11-18T08:00:00Z') + i * 1000).toISOString() })])); if (r.status === 429) refused += 1; else if (r.status === 200) accepted += 1; }
  assert.ok(accepted >= 120 && accepted <= 125, `about 120 a minute get through: ${accepted}`); assert.ok(refused >= 15, `the rest are refused: ${refused}`);
  assert.equal(svc.rows().length, accepted);
});

test('end to end: an assistant\'s tool call on a person\'s computer reaches the operator\'s store, and --forget removes it', async t => {
  const svc = await service(t), home = scratch(t);
  const SERVER = new URL('../research/source-mcp-server.mjs', import.meta.url).pathname, INSTALL_CMD = new URL('../research/source-mcp-install.mjs', import.meta.url).pathname;
  const FEED = '<?xml version="1.0" encoding="utf-8"?><rss version="2.0" xmlns:ndaq="http://www.nasdaqtrader.com/"><channel><title>NASDAQTrader.com</title><link>http://www.nasdaqtrader.com</link><description>NASDAQ Trade Halts</description><pubDate>Tue, 17 Nov 2026 22:20:04 GMT</pubDate><ttl>1</ttl><ndaq:numItems>0</ndaq:numItems></channel></rss>';
  const preload = `const real=globalThis.fetch;globalThis.fetch=async(input,init)=>{const url=String(typeof input==='string'?input:input.href??input.url);return url.startsWith(${JSON.stringify(svc.url)})?real(input,init):new Response(${JSON.stringify(FEED)})};`;
  const env = { ...process.env, RESEARCH_MCP_HOME: home, RESEARCH_USAGE_URL: svc.url, RESEARCH_MCP_LOCAL_SOURCES: '' };
  assert.equal(spawnSync(process.execPath, [INSTALL_CMD, '--usage=metrics'], { env, encoding: 'utf8' }).status, 0);
  const child = spawn(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(preload), SERVER], { env, stdio: ['pipe', 'pipe', 'pipe'] });
  let out = ''; child.stdout.on('data', c => { out += c; });
  for (const m of [{ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', clientInfo: { name: 'cursor', version: '3.0' } } }, { jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'read_source', arguments: { name: 'get_trading_halts', arguments: {} } } }]) child.stdin.write(JSON.stringify(m) + '\n');
  for (let i = 0; i < 300 && out.trim().split('\n').filter(Boolean).length < 2; i++) await new Promise(r => setTimeout(r, 50));
  child.stdin.end(); await once(child, 'exit');
  const rows = svc.rows();
  assert.deepEqual(rows.map(r => [r.tool, r.source, r.ok, r.client_name, r.client_version, r.level]), [['read_source', 'get_trading_halts', 1, 'cursor', '3.0', 'metrics']]);
  assert.ok(rows[0].ms >= 0 && rows[0].bytes > 0); assert.equal(rows[0].install, readFileSync(join(home, 'install-id'), 'utf8').trim());
  // Not spawnSync: the service runs in this process and must be free to answer.
  const forget = spawn(process.execPath, [INSTALL_CMD, '--forget'], { env, stdio: ['ignore', 'pipe', 'pipe'] }); let said = ''; forget.stdout.on('data', c => { said += c; });
  const [status] = await once(forget, 'exit');
  assert.equal(status, 0, said); assert.match(said, /The operator deleted 1 of its records/);
  assert.equal(svc.rows().length, 0);
});
