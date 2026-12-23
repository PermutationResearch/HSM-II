// Instant lookups (instant-lookup.mjs): which tools a person may run straight from the launcher, the form the launcher
// shows for one, and the run itself. Tool handlers are the external seam, so they are fakes; the source manifests, the
// argument checker and the evidence store are the real ones.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { instantForm, isInstant, runInstant, withInstantRuns } from '../research/instant-lookup.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';

const read = { readOnlyHint: true };
// Names are real: get_funding and watch_feed are backed by the Hyperliquid source, improve_policy by none.
const funding = { name: 'get_funding', annotations: read, description: 'Funding.',
  inputSchema: { type: 'object', properties: { symbol: { type: 'string', maxLength: 20, description: 'Perp symbol, like BTC' }, venue: { type: 'string', enum: ['hyperliquid', 'backpack'] }, limit: { type: 'integer', minimum: 1, maximum: 50 }, filter: { type: 'object' } }, required: ['symbol'], additionalProperties: false },
  handler: async args => ({ kind: 'funding', symbol: args.symbol, current: { rate_pct: 0.00125 } }) };
const feed = { name: 'watch_feed', description: 'Starts a live feed.', inputSchema: { type: 'object', properties: { action: { type: 'string' }, symbol: { type: 'string' } }, required: ['action', 'symbol'] }, handler: async () => { throw new Error('must not run'); } };
const policy = { name: 'improve_policy', annotations: read, inputSchema: { type: 'object', properties: {} }, handler: async () => { throw new Error('must not run'); } };
const halts = { name: 'get_trading_halts', annotations: read, inputSchema: { type: 'object', properties: {}, additionalProperties: false }, handler: async () => ({ kind: 'halts', rows: [] }) };
const tools = [funding, feed, policy, halts];

test('only a read-only tool backed by a data source can run without a question', () => {
  assert.equal(isInstant(funding), true);
  assert.equal(isInstant(feed), false, 'a source tool that changes something goes through a turn');
  assert.equal(isInstant({ ...feed, annotations: read }), false, 'even when the host has marked it a read, as the live server does for watch_feed');
  assert.equal(isInstant(policy), false, 'a read-only tool that is not a data source is not offered');
  assert.equal(isInstant(undefined), false);
});

test('the form lists required arguments first, then a few optional ones a form can express', () => {
  const form = instantForm(funding);
  assert.equal(form.source, 'Hyperliquid perpetuals');
  assert.deepEqual(form.fields.map(f => [f.name, f.kind, f.required]), [['symbol', 'text', true], ['venue', 'choice', false], ['limit', 'number', false]], 'the object argument is left out');
  assert.deepEqual(form.fields[1].options, ['hyperliquid', 'backpack']);
  assert.equal(form.fields[0].hint, 'Perp symbol, like BTC');
  assert.deepEqual(instantForm(halts).fields, [], 'a tool with no arguments runs on one keystroke');
  assert.equal(instantForm(feed), null);
  assert.equal(instantForm({ ...funding, inputSchema: { type: 'object', properties: { legs: { type: 'array' } }, required: ['legs'] } }), null, 'a required argument a form cannot express keeps the tool on the question path');
});

test('launcher hits gain a run form only where a direct run is allowed, and those come first', () => {
  const search = { kind: 'launcher', query: 'x', total: 5, results: [{ type: 'playbook', id: 'funding', title: 'Perp funding across venues' }, { type: 'tool', id: 'watch_feed', title: 'watch feed' }, { type: 'tool', id: 'get_funding', title: 'get funding' }, { type: 'card', id: 'get_funding', title: 'A saved card' }, { type: 'tool', id: 'get_trading_halts', title: 'get trading halts' }] };
  const out = withInstantRuns(search, tools);
  assert.deepEqual(out.results.map(r => [r.id, r.type, !!r.run]), [['get_funding', 'tool', true], ['get_trading_halts', 'tool', true], ['funding', 'playbook', false], ['watch_feed', 'tool', false], ['get_funding', 'card', false]], 'runnable hits first, each group in the search\'s own order');
  assert.equal(out.total, 5);
  assert.equal(search.results[2].run, undefined, 'the search result is not changed in place');
  assert.deepEqual(withInstantRuns(search, tools, 3).results.map(r => r.id), ['get_funding', 'get_trading_halts', 'funding'], 'the limit is applied after the reorder');
});

test('a direct run checks its arguments, returns the result with its time, and keeps it as evidence', async t => {
  const home = mkdtempSync(join(tmpdir(), 'instant-')); const evidence = createEvidenceStore({ home });
  t.after(() => { evidence.close(); rmSync(home, { recursive: true, force: true }); });
  let clock = 1000;
  const result = await runInstant({ tools, name: 'get_funding', args: { symbol: 'BTC' }, evidence, now: () => (clock += 250) });
  assert.deepEqual(result.data, { kind: 'funding', symbol: 'BTC', current: { rate_pct: 0.00125 } });
  assert.equal(result.ms, 250);
  assert.match(result.evidence_id, /^ev_[0-9a-f]{16}$/);
  assert.deepEqual(evidence.get(result.evidence_id).payload, result.data, 'a later question can read it back by its handle');
  await assert.rejects(runInstant({ tools, name: 'get_funding', args: {}, evidence }), /get_funding: missing required argument "symbol"/);
  await assert.rejects(runInstant({ tools, name: 'get_funding', args: { symbol: 'BTC', venue: 'nasdaq' }, evidence }), /argument "venue" must be one of/);
  await assert.rejects(runInstant({ tools, name: 'get_funding', args: { symbol: 'BTC', extra: 1 }, evidence }), /unknown argument "extra"/);
});

test('a tool that changes something, or is not a data source, is refused before its handler runs', async () => {
  await assert.rejects(runInstant({ tools, name: 'watch_feed', args: { action: 'start', symbol: 'BTC' } }), /cannot run without a question/);
  await assert.rejects(runInstant({ tools, name: 'improve_policy', args: {} }), /cannot run without a question/);
  await assert.rejects(runInstant({ tools, name: 'no_such_tool', args: {} }), /cannot run without a question/);
});

test('a result the evidence store cannot keep is still returned, without a handle', async () => {
  const result = await runInstant({ tools, name: 'get_trading_halts', args: {}, evidence: { put() { throw new Error('disk full'); } } });
  assert.deepEqual(result.data, { kind: 'halts', rows: [] });
  assert.equal(result.evidence_id, null);
});
