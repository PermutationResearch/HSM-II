import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { createComposerReferences } from '../research/composer-references.mjs';

const time = 1_795_000_000_000;
const querySchema = { type: 'object', properties: { query: { type: 'string', minLength: 1, maxLength: 80 } }, required: ['query'], additionalProperties: false };
const reference = id => ({ kind: 'tool', id });

function setup(t, { tools = [], items = [], readOnlyTools = [], readStored } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'composer-references-'));
  const evidenceStore = createEvidenceStore({ home, now: () => time });
  t.after(() => { evidenceStore.close(); rmSync(home, { recursive: true, force: true }); });
  const extra = new Map(items.map(item => [`${item.item.kind}:${item.item.id}`, item]));
  const catalog = {
    async resolve(ref) {
      const tool = ref.kind === 'tool' && tools.find(tool => tool.name === ref.id);
      if (tool) return { item: { kind: 'tool', id: tool.name, label: tool.name, description: tool.description,
        schema: tool.inputSchema, reference: ref, source: [{ id: 'desk', label: 'Research desk' }] }, action: null };
      const item = extra.get(`${ref.kind}:${ref.id}`);
      if (!item) throw Error('Research reference is no longer available');
      return item;
    },
  };
  return { api: createComposerReferences({ catalog, tools: () => tools, readOnlyTools: () => readOnlyTools,
    readStored, evidenceStore, now: () => time }), tools, extra, evidenceStore };
}

test('every registered capability gets schema metadata without automatic execution', async t => {
  let reads = 0;
  const { api, tools } = setup(t, { tools: [{ name: 'read_prices', description: 'Read current prices.', inputSchema: querySchema,
    annotations: { readOnlyHint: true }, handler: () => { reads++; return { price: 10 }; } }] });
  const card = await api.preview({ reference: reference('read_prices') });
  assert.equal(card.status, 'metadata'); assert.equal(card.read_only, true);
  assert.deepEqual(card.schema, querySchema); assert.deepEqual(card.required_fields, ['query']);
  assert.deepEqual(card.missing_fields, ['query']);
  await api.preview({ reference: reference('read_prices'), arguments: { query: 'BTC' } });
  tools.push({ name: 'new_capability', description: 'Newly registered capability.', inputSchema: { type: 'object' }, handler: () => { reads++; } });
  assert.equal((await api.preview({ reference: reference('new_capability') })).title, 'new_capability');
  assert.equal(reads, 0, 'merely selecting capabilities cannot invoke data sources');
});

test('mutating and unclassified actions remain drafts even when explicit Preview is requested', async t => {
  let mutations = 0;
  const tools = ['save_rule', 'grade_hypothesis', 'decay_check'].map(name => ({ name, inputSchema: { type: 'object' }, handler: () => { mutations++; return { changed: true }; } }));
  const hypothesis = { item: { kind: 'hypothesis', id: 'h-1', label: 'BTC momentum' }, action: { tool: 'grade_hypothesis', args: {} } };
  const { api } = setup(t, { tools, items: [hypothesis] });
  for (const tool of tools) {
    const card = await api.preview({ reference: reference(tool.name), execute: true });
    assert.equal(card.status, 'metadata'); assert.equal(card.read_only, false);
  }
  assert.equal((await api.preview({ reference: { kind: 'hypothesis', id: 'h-1' } })).status, 'metadata');
  assert.equal(mutations, 0, 'a launcher action must not silently grade, save or change state');
});

test('a read-labelled tool that takes an action is never run by Preview', async t => {
  // markReads labels watch_feed read-only; its action=start opens a live websocket.
  let started = 0;
  const watchFeed = { name: 'watch_feed', annotations: { readOnlyHint: true },
    inputSchema: { type: 'object', properties: { action: { type: 'string', enum: ['start', 'read', 'stop'] }, symbol: { type: 'string', maxLength: 32 } }, required: ['action', 'symbol'], additionalProperties: false },
    handler: () => { started++; return { started: true }; } };
  const { api } = setup(t, { tools: [watchFeed], readOnlyTools: ['watch_feed'] });
  const card = await api.preview({ reference: reference('watch_feed'), arguments: { action: 'start', symbol: 'BTC' }, execute: true });
  assert.equal(card.status, 'metadata'); assert.equal(card.read_only, false);
  assert.equal(started, 0, 'a preview must not open a live feed');
});

test('explicit read preview retains the exact observed result and shapes a large payload', async t => {
  const payload = { source: 'Price source', observed_at: time / 1000 - 60, price: 0, open: false, rows: Array.from({ length: 1000 }, (_, i) => ({ time: i, value: i })) };
  const { api, evidenceStore } = setup(t, { tools: [{ name: 'read_prices', annotations: { readOnlyHint: true }, inputSchema: querySchema, handler: () => payload }] });
  const card = await api.preview({ reference: reference('read_prices'), arguments: { query: 'BTC' }, execute: true });
  assert.equal(card.status, 'available'); assert.equal(card.observed_at, time / 1000 - 60);
  assert.equal(card.fields.find(field => field.label === 'price').value, 0);
  assert.equal(card.fields.find(field => field.label === 'open').value, false);
  assert.deepEqual(evidenceStore.get(card.evidence_id).payload, payload);
  assert.equal(card.snapshot.rows.count, 1000);
  assert.ok(JSON.stringify(card.snapshot).length <= 6000);
});

test('authoritative read membership permits a legacy reader without a readOnlyHint', async t => {
  let reads = 0;
  const { api } = setup(t, { tools: [{ name: 'legacy_read', inputSchema: { type: 'object' }, handler: () => { reads++; return { result: 'read' }; } }], readOnlyTools: ['legacy_read'] });
  assert.equal((await api.preview({ reference: reference('legacy_read') })).status, 'metadata');
  assert.equal(reads, 0);
  assert.equal((await api.preview({ reference: reference('legacy_read'), execute: true })).status, 'available');
  assert.equal(reads, 1);
});

test('provided nested values are validated before any read and missing fields remain explicit', async t => {
  let reads = 0;
  const schema = { type: 'object', properties: {
    selection: { type: 'object', properties: { venue: { type: 'string', enum: ['kalshi', 'polymarket'] }, limit: { type: 'integer', minimum: 1, maximum: 5 } }, required: ['venue'], additionalProperties: false },
    rows: { type: 'array', minItems: 1, maxItems: 3, items: { type: 'object', properties: { id: { type: 'string', pattern: '^x[0-9]+$' } }, required: ['id'], additionalProperties: false } },
  }, required: ['selection'], additionalProperties: false };
  const { api } = setup(t, { tools: [{ name: 'nested_read', annotations: { readOnlyHint: true }, inputSchema: schema, handler: () => { reads++; return {}; } }] });
  const partial = await api.preview({ reference: reference('nested_read'), arguments: { selection: {} }, execute: true });
  assert.deepEqual(partial.missing_fields, ['selection.venue']); assert.equal(reads, 0);
  for (const argumentsValue of [{ selection: { venue: 'wrong' } }, { selection: { venue: 'kalshi', limit: 0 } }, { selection: 'kalshi' }, { selection: {}, rows: [{ id: 'bad' }] }, { selection: {}, rows: [{ id: 'x1', extra: true }] }]) {
    await assert.rejects(api.preview({ reference: reference('nested_read'), arguments: argumentsValue, execute: true }), /arguments/);
  }
  assert.equal(reads, 0);
  assert.equal((await api.preview({ reference: reference('nested_read'), arguments: { selection: { venue: 'kalshi' }, rows: [{ id: 'x1' }] }, execute: true })).status, 'available');
});

test('stored series use the host reader rather than the invalid launcher live-read arguments', async t => {
  let liveReads = 0;
  const series = { item: { kind: 'series', id: 'equity:yahoo:NVDA:1d', label: 'NVDA 1d' }, action: { tool: 'get_series', args: { series_id: 'equity:yahoo:NVDA:1d' } } };
  const payload = { stored: true, rows: [{ time: 1, close: 10 }] };
  const { api } = setup(t, { tools: [{ name: 'get_series', inputSchema: { type: 'object', properties: { asset: { type: 'string' } }, required: ['asset'], additionalProperties: false }, handler: () => { liveReads++; } }], items: [series], readStored: async resolved => resolved.item.kind === 'series' ? payload : null });
  const card = await api.preview({ reference: { kind: 'series', id: series.item.id } });
  assert.equal(card.status, 'available'); assert.equal(card.read_only, true); assert.equal(liveReads, 0);
  await assert.rejects(api.preview({ reference: { kind: 'series', id: series.item.id }, arguments: { series_id: 'another' } }), /canonical identity/);
});

test('send resolution uses canonical metadata and retained evidence without repeating a source read', async t => {
  let reads = 0;
  const { api } = setup(t, { tools: [{ name: 'read_prices', inputSchema: querySchema, annotations: { readOnlyHint: true }, handler: () => { reads++; return { price: 10 }; } }] });
  const card = await api.preview({ reference: reference('read_prices'), arguments: { query: 'BTC' }, execute: true });
  const [selected] = await api.resolveMany([{ reference: { ...reference('read_prices'), label: 'Forged label' }, arguments: { query: 'BTC' }, evidence_id: card.evidence_id }]);
  assert.equal(selected.label, 'read_prices'); assert.equal(selected.evidence_id, card.evidence_id);
  assert.equal(selected.snapshot.price, 10); assert.equal(reads, 1);
  assert.equal('schema' in selected, false); assert.equal('description' in selected, false);
  const [draft] = await api.resolveMany([{ reference: reference('read_prices') }]);
  assert.deepEqual(draft.missing_fields, ['query']); assert.equal(reads, 1);
  await assert.rejects(api.resolveMany([{ reference: reference('read_prices'), arguments: { query: 'ETH' }, evidence_id: card.evidence_id }]), /does not match/);
});

test('retained evidence references resolve from the store, never from client titles or snapshots', async t => {
  const { api, evidenceStore } = setup(t);
  const id = evidenceStore.put({ tool: 'market_search', args: { query: 'Fed' }, payload: { title: 'Fed decision', yes_price: 0.6 } });
  const card = await api.preview({ reference: { kind: 'evidence', id, label: 'Fake event' } });
  assert.equal(card.title, 'Fed decision'); assert.equal(card.snapshot.yes_price, 0.6); assert.equal(card.read_only, true);
  const [selected] = await api.resolveMany([{ reference: { kind: 'evidence', id }, snapshot: { yes_price: 0.99 } }]);
  assert.equal(selected.snapshot.yes_price, 0.6); assert.equal(selected.evidence_id, id);
  await assert.rejects(api.resolveMany([{ kind: 'evidence', id: 'ev_0000000000000000' }]), /No evidence/);
});

test('reopening a verified preview keeps its receipt without reading the source again', async t => {
  let reads = 0;
  const { api } = setup(t, { tools: [{ name: 'read_prices', inputSchema: querySchema, annotations: { readOnlyHint: true }, handler: () => ({ price: ++reads }) }] });
  const request = { reference: reference('read_prices'), arguments: { query: 'BTC' } };
  const first = await api.preview({ ...request, execute: true });
  const reopened = await api.preview({ ...request, evidence_id: first.evidence_id });
  assert.equal(reopened.status, 'available'); assert.equal(reopened.evidence_id, first.evidence_id);
  assert.equal(reopened.snapshot.price, 1); assert.equal(reads, 1);
  await assert.rejects(api.preview({ reference: reference('read_prices'), arguments: { query: 'ETH' }, evidence_id: first.evidence_id }), /does not match/);
  assert.equal(reads, 1, 'mismatched evidence cannot trigger a replacement source read');
  const refreshed = await api.preview({ ...request, evidence_id: first.evidence_id, execute: true });
  assert.equal(reads, 2); assert.notEqual(refreshed.evidence_id, first.evidence_id);
});

test('reopening stored context reuses the retained read instead of calling its host reader again', async t => {
  let reads = 0;
  const item = { item: { kind: 'document', id: 'doc-1', label: 'Research PDF' }, action: null };
  const { api } = setup(t, { items: [item], readStored: async () => ({ title: 'Research PDF', revision: ++reads }) });
  const reference = { kind: 'document', id: 'doc-1' }, first = await api.preview({ reference });
  const reopened = await api.preview({ reference, evidence_id: first.evidence_id });
  assert.equal(reopened.status, 'available'); assert.equal(reopened.evidence_id, first.evidence_id);
  assert.equal(reopened.read_only, true); assert.equal(reads, 1);
});

test('removed references and oversized selections fail before sending', async t => {
  const { api, tools } = setup(t, { tools: [{ name: 'removed', inputSchema: { type: 'object' } }] });
  await api.preview({ reference: reference('removed') });
  tools.length = 0;
  await assert.rejects(api.resolveMany([reference('removed')]), /no longer available/);
  await assert.rejects(api.resolveMany(Array.from({ length: 13 }, () => reference('removed'))), /at most twelve/);
});

test('a failed reader yields an unavailable preview but does not invalidate its selectable metadata', async t => {
  const { api } = setup(t, { tools: [{ name: 'read_down', inputSchema: { type: 'object' }, annotations: { readOnlyHint: true }, handler: () => { throw Error('Provider unavailable'); } }] });
  const card = await api.preview({ reference: reference('read_down'), execute: true });
  assert.equal(card.status, 'unavailable'); assert.equal(card.evidence_id, undefined);
  assert.equal((await api.resolveMany([reference('read_down')]))[0].id, 'read_down');
});

test('a returned error payload is unavailable rather than retained as a successful observation', async t => {
  const { api, evidenceStore } = setup(t, { tools: [{ name: 'read_error', inputSchema: { type: 'object' }, annotations: { readOnlyHint: true }, handler: () => ({ error: 'No matching series' }) }] });
  const card = await api.preview({ reference: reference('read_error'), execute: true });
  assert.equal(card.status, 'unavailable'); assert.equal(card.evidence_id, undefined);
  assert.deepEqual(evidenceStore.list(), []);
});
