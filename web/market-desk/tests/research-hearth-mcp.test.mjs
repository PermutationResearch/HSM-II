// The Hearth MCP endpoint through its HTTP edge: auth, the two tools, the
// receipt it hands back, and reopen. Providers are faked at fetch; the run
// store is real SQLite in a temp home.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { once } from 'node:events';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createVenueCompare } from '../../research/core/venue-compare.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';
import { HEARTH_MCP_PATH, TOKEN_FILE, bearerMatches, createHearthMcpHttpServer, createHearthResearchServer, loadToken } from '../research/hearth-mcp-server.mjs';

const TOKEN = 'a'.repeat(64);
const THREAD = '0b9e7a8c-4f3e-4d2a-9c1b-2e5f6a7b8c9d';
const QUESTION = 'How does BTC compare between Backpack and Hyperliquid?';
const json = (value, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'content-type': 'application/json' } });

const backpackBody = { asks: [['75699.3', '0.0099'], ['75699.2', '0.5']], bids: [['75698.5', '0.33009'], ['75698.6', '0.60327']], lastUpdateId: '1', timestamp: 1794079646720838 };
const hyperliquidBody = [{ universe: [{ name: 'BTC' }] }, [{ midPx: '75773.5', markPx: '75773.0', oraclePx: '75790.3', prevDayPx: '75699.0', funding: '0.0000125' }]];
const polymarketBody = { events: [{ title: 'Bitcoin above 80k', slug: 'btc-80k', markets: [{ question: 'Will BTC close above 80k?', closed: false, outcomes: '["Yes","No"]', outcomePrices: '["0.455","0.545"]', clobTokenIds: '["11","22"]', endDate: '2026-12-31' }] }] };

function fakeFetch({ gate } = {}) {
  return async (url, options = {}) => {
    const text = String(url);
    if (gate) await gate;
    if (text.includes('backpack')) return json(backpackBody);
    if (text.includes('hyperliquid')) return JSON.parse(options.body).dex === 'xyz' ? json([{ universe: [] }, []]) : json(hyperliquidBody);
    if (text.includes('polymarket')) return json(polymarketBody);
    throw new Error(`Unexpected request: ${text}`);
  };
}

async function serve(t, { gate, maxConcurrent, maxQueued, queueWaitMs } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'hearth-mcp-'));
  let time = 1794079646000;
  const venueCompare = createVenueCompare({ home, fetchImpl: fakeFetch({ gate }), now: () => (time += 10) });
  const http = createHearthMcpHttpServer({ server: createHearthResearchServer({ venueCompare, maxConcurrent, maxQueued, queueWaitMs }), token: TOKEN });
  http.listen(0, '127.0.0.1');
  await once(http, 'listening');
  t.after(async () => { http.close(); await once(http, 'close'); venueCompare.close(); rmSync(home, { recursive: true, force: true }); });
  const url = `http://127.0.0.1:${http.address().port}${HEARTH_MCP_PATH}`;
  let id = 0;
  const post = (message, headers = {}) => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${TOKEN}`, ...headers }, body: JSON.stringify(message) });
  const rpc = async (method, params) => (await (await post({ jsonrpc: '2.0', id: ++id, method, params })).json());
  const call = async (name, args) => (await rpc('tools/call', { name, arguments: args })).result;
  return { home, url, post, rpc, call };
}

test('requests without the bearer, with a browser Origin, or off the path are refused', async t => {
  const { url, post } = await serve(t);
  const init = { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18' } };
  assert.equal((await post(init, { authorization: '' })).status, 401);
  assert.equal((await post(init, { authorization: `Bearer ${'b'.repeat(64)}` })).status, 401);
  assert.equal((await post(init, { origin: 'http://evil.example' })).status, 403);
  assert.equal((await fetch(url.replace(HEARTH_MCP_PATH, '/other'), { method: 'POST', headers: { authorization: `Bearer ${TOKEN}` }, body: '{}' })).status, 404);
  assert.equal((await post(init)).status, 200);
});

test('initialize echoes the offered version and only the two research tools are listed', async t => {
  const { rpc } = await serve(t);
  const init = await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'hearth', version: '1' } });
  assert.equal(init.result.protocolVersion, '2025-06-18');
  const list = await rpc('tools/list', {});
  assert.deepEqual(list.result.tools.map(tool => tool.name), ['compare_venue_prices', 'verify_research_run']);
  for (const tool of list.result.tools) assert.match(tool.description.split('\n').at(-1), /^Use (for|to) .+\. Pass .+/, `${tool.name} ends with a when/what-to-pass hint`);
  const withModels = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/list' }, createHearthResearchServer({ venueCompare: {}, modelComparison: async () => ({}) }));
  const models = withModels.result.tools.find(tool => tool.name === 'compare_model_perspectives');
  assert.match(models.description.split('\n').at(-1), /^Use for .+\. Pass question and 2 or 3 providers/);
});

test('a comparison returns a saved receipt that matches its envelope and records the Hearth thread', async t => {
  const { home, call } = await serve(t);
  const result = await call('compare_venue_prices', { question: `${QUESTION} What do prediction markets say?`, caller_thread: THREAD });
  assert.equal(result.isError, false);
  const out = result.structuredContent;
  assert.equal(out.saved, true);
  assert.equal(out.reproduced, true);
  assert.deepEqual(out.mismatches, []);
  assert.match(out.receipt.id, /^[0-9a-f]{64}$/);
  assert.equal(out.receipt.id, out.envelope.receipt_id);
  assert.equal(out.receipt.run_id, out.envelope.run_id);
  assert.equal(out.receipt.durability, 'synchronous-full');
  assert.equal(out.receipt.snapshot_ids.length, 3);
  assert.equal(out.envelope.figures_decimal.difference_bps, '-9.8451');
  assert.equal(out.envelope.render, undefined, 'the cards stay out of the reply');
  assert.ok(out.evidence.some(event => event.type === 'book'));
  assert.ok(out.evidence.some(event => event.type === 'market'));
  assert.ok(out.evidence.some(event => event.type === 'ui_spec' && event.partial === false));
  assert.ok(JSON.stringify(out).length < 30000, `reply is ${JSON.stringify(out).length} characters`);
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'), { readOnly: true });
  t.after(() => db.close());
  assert.equal(db.prepare('SELECT thread_id FROM research_runs WHERE id=?').get(out.envelope.run_id).thread_id, `hearth:${THREAD}`);
});

test('verify reproduces a saved run and reports altered evidence', async t => {
  const { home, call } = await serve(t);
  const run = (await call('compare_venue_prices', { question: QUESTION })).structuredContent;
  const good = (await call('verify_research_run', { run_id: run.envelope.run_id })).structuredContent;
  assert.equal(good.saved, true);
  assert.equal(good.reproduced, true);
  assert.equal(good.receipt.id, run.receipt.id);
  assert.deepEqual(good.evidence, run.evidence, 'verification reopens the same saved visual evidence');

  const db = new DatabaseSync(join(home, 'research-runs.sqlite'));
  const { snapshot_id: id } = db.prepare("SELECT snapshot_id FROM run_snapshots WHERE run_id=? AND role='hyperliquid'").get(run.envelope.run_id);
  const { body } = db.prepare('SELECT body FROM evidence_snapshots WHERE id=?').get(id);
  db.exec('DROP TRIGGER evidence_no_update');
  db.prepare('UPDATE evidence_snapshots SET body=? WHERE id=?').run(body.replace('"midPx":"75773.5"', '"midPx":"70000.0"'), id);
  db.close();
  const bad = (await call('verify_research_run', { run_id: run.envelope.run_id })).structuredContent;
  assert.equal(bad.reproduced, false);
  assert.deepEqual(bad.evidence, [], 'changed evidence is never shown as reproduced');
  assert.ok(bad.mismatches.includes('snapshot:hyperliquid'), bad.mismatches.join());
});

test('an unknown run is a tool error, and arguments outside the schema are refused', async t => {
  const { rpc, call } = await serve(t);
  const unknown = await call('verify_research_run', { run_id: THREAD });
  assert.equal(unknown.isError, true);
  assert.match(unknown.content[0].text, /no saved run/);
  const extra = await rpc('tools/call', { name: 'compare_venue_prices', arguments: { question: QUESTION, order: 'buy' } });
  assert.equal(extra.error.code, -32602);
  const missing = await rpc('tools/call', { name: 'compare_venue_prices', arguments: {} });
  assert.equal(missing.error.code, -32602);
});

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
const savedRuns = home => {
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'), { readOnly: true });
  try { return db.prepare('SELECT COUNT(*) AS n FROM research_runs').get().n; } finally { db.close(); }
};

test('the default runs two comparisons at once and queues a third until a slot frees', async t => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const gated = await serve(t, { gate });
  const first = gated.call('compare_venue_prices', { question: QUESTION });
  const second = gated.call('compare_venue_prices', { question: QUESTION });
  await pause(50);
  const third = gated.call('compare_venue_prices', { question: QUESTION });
  await pause(50);
  assert.equal(savedRuns(gated.home), 2, 'the third has not started a batch while it waits');
  release();
  const results = await Promise.all([first, second, third]);
  assert.ok(results.every(result => result.structuredContent?.saved), JSON.stringify(results.map(r => r.content?.[0]?.text)));
  assert.equal(new Set(results.map(r => r.structuredContent.envelope.run_id)).size, 3, 'three distinct runs, no duplicate');
  assert.equal(results[0].structuredContent.queued_ms, 0);
  assert.ok(results[2].structuredContent.queued_ms >= 40, `the third says it was queued: ${results[2].structuredContent.queued_ms}`);
});

test('a call beyond the queue is refused at once and starts nothing', async t => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const { call, home } = await serve(t, { gate, maxConcurrent: 1, maxQueued: 1 });
  const first = call('compare_venue_prices', { question: QUESTION });
  await pause(50);
  const queued = call('compare_venue_prices', { question: QUESTION });
  await pause(50);
  const refused = await call('compare_venue_prices', { question: QUESTION });
  assert.equal(refused.isError, true);
  assert.match(refused.content[0].text, /queue is full; nothing was started/);
  release();
  assert.ok((await first).structuredContent.saved);
  assert.ok((await queued).structuredContent.saved);
  assert.equal(savedRuns(home), 2);
});

test('a queued call that waits its full time is refused and never runs', async t => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const { call, home } = await serve(t, { gate, maxConcurrent: 1, queueWaitMs: 100 });
  const first = call('compare_venue_prices', { question: QUESTION });
  await pause(50);
  const late = await call('compare_venue_prices', { question: QUESTION });
  assert.equal(late.isError, true);
  assert.match(late.content[0].text, /in the queue and comparisons are still running; nothing was started/);
  release();
  assert.ok((await first).structuredContent.saved);
  assert.equal(savedRuns(home), 1);
});

test('a caller that disconnects while queued leaves the queue and never runs', async t => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const { call, url, home } = await serve(t, { gate, maxConcurrent: 1 });
  const first = call('compare_venue_prices', { question: QUESTION });
  await pause(50);
  const controller = new AbortController();
  const gone = fetch(url, { method: 'POST', signal: controller.signal, headers: { 'content-type': 'application/json', authorization: `Bearer ${TOKEN}` },
    body: JSON.stringify({ jsonrpc: '2.0', id: 99, method: 'tools/call', params: { name: 'compare_venue_prices', arguments: { question: QUESTION } } }) });
  await pause(50);
  controller.abort();
  await assert.rejects(gone);
  await pause(50);
  release();
  assert.ok((await first).structuredContent.saved);
  const after = await call('compare_venue_prices', { question: QUESTION });
  assert.ok(after.structuredContent.saved);
  assert.equal(after.structuredContent.queued_ms, 0, 'the slot was freed, not handed to the departed caller');
  assert.equal(savedRuns(home), 2, 'only the first and the later call ran');
});

test('queue bounds are validated', () => {
  const venueCompare = { tool() {}, reopen() {} };
  assert.throws(() => createHearthResearchServer({ venueCompare, maxQueued: 5 }), /maxQueued/);
  assert.throws(() => createHearthResearchServer({ venueCompare, queueWaitMs: 0 }), /queueWaitMs/);
});

// A stand-in for createVenueCompare whose store answers are chosen per test.
function stubVenues({ committed = true, readbackId = 'r'.repeat(64), status = 'committed' } = {}) {
  const runId = THREAD;
  const receipt = readbackId === null ? null : { id: readbackId, run_id: runId, output_sha256: 'o'.repeat(64), snapshot_ids: [] };
  return {
    tool: () => ({ handler: async () => ({ kind: 'research_run', run_id: runId, committed, receipt_id: committed ? 'r'.repeat(64) : null, render: { book: {} } }) }),
    reopen: () => ({ run: { status }, receipt, reproduced: status === 'committed', mismatches: [] }),
  };
}

const callStub = async (venueCompare, name, args) => {
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } }, createHearthResearchServer({ venueCompare }));
  return reply.result.structuredContent;
};

test('a run the store did not acknowledge is reported unsaved, with no receipt', async () => {
  const unsaved = await callStub(stubVenues({ committed: false, readbackId: null, status: 'failed' }), 'compare_venue_prices', { question: QUESTION });
  assert.equal(unsaved.saved, false);
  assert.equal(unsaved.receipt, null);
  assert.deepEqual(unsaved.evidence, []);
  const disagreeing = await callStub(stubVenues({ readbackId: 'x'.repeat(64) }), 'compare_venue_prices', { question: QUESTION });
  assert.equal(disagreeing.saved, false, 'a readback receipt that differs from the payload is not a save');
  assert.equal(disagreeing.receipt, null);
});

test('verify calls a run saved only when it is committed', async () => {
  const open = await callStub(stubVenues({ status: 'open' }), 'verify_research_run', { run_id: THREAD });
  assert.equal(open.saved, false);
  assert.equal(open.status, 'open');
});

test('oversized visual evidence leaves a usable receipt and names the fallback', async () => {
  const venues = stubVenues();
  const reopen = venues.reopen;
  venues.reopen = id => ({ ...reopen(id), events: [{ type: 'book', data: { description: 'x'.repeat(30000) } }] });
  const result = await callStub(venues, 'compare_venue_prices', { question: QUESTION });
  assert.equal(result.saved, true);
  assert.deepEqual(result.evidence, []);
  assert.match(result.evidence_error, /too large/i);
});

test('the token file is created private and a readable one is refused', t => {
  const home = mkdtempSync(join(tmpdir(), 'hearth-mcp-token-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const { token } = loadToken(home);
  assert.match(token, /^[0-9a-f]{64}$/);
  assert.equal(loadToken(home).token, token, 'the token is stable across starts');
  chmodSync(join(home, TOKEN_FILE), 0o644);
  assert.throws(() => loadToken(home), /must not be readable/);
  writeFileSync(join(home, TOKEN_FILE), 'short\n', { mode: 0o600 });
  chmodSync(join(home, TOKEN_FILE), 0o600);
  assert.throws(() => loadToken(home), /at least 32/);
});

test('bearer comparison needs the exact token', () => {
  assert.equal(bearerMatches(`Bearer ${TOKEN}`, TOKEN), true);
  assert.equal(bearerMatches(`Bearer ${TOKEN}x`, TOKEN), false);
  assert.equal(bearerMatches(TOKEN, TOKEN), false);
  assert.equal(bearerMatches(undefined, TOKEN), false);
});

test('a caller that disconnects before the reply leaves no saved run behind', async t => {
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  t.after(() => release());
  const { home, url } = await serve(t, { gate });
  const controller = new AbortController();
  const call = fetch(url, {
    method: 'POST', signal: controller.signal,
    headers: { 'content-type': 'application/json', authorization: `Bearer ${TOKEN}` },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'compare_venue_prices', arguments: { question: QUESTION } } }),
  });
  setTimeout(() => controller.abort(), 50); // Hearth's deadline passed
  await assert.rejects(call);
  await new Promise(resolve => setTimeout(resolve, 100));
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'), { readOnly: true });
  t.after(() => db.close());
  const run = db.prepare('SELECT status, failure FROM research_runs').get();
  assert.equal(run.status, 'failed');
  assert.match(run.failure, /^Stopped before saving: the caller closed the request/);
  assert.equal(db.prepare('SELECT count(*) AS n FROM run_receipts').get().n, 0);
});
