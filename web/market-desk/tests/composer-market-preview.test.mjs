import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { createComposerReferences } from '../research/composer-references.mjs';

function setup(t, tools) {
  const home = mkdtempSync(join(tmpdir(), 'composer-market-visual-'));
  const evidenceStore = createEvidenceStore({ home });
  t.after(() => { evidenceStore.close(); rmSync(home, { recursive: true, force: true }); });
  const catalog = { resolve: async () => { throw Error('No matching catalog item'); } };
  const api = createComposerReferences({ catalog, tools: () => tools, evidenceStore });
  const keep = payload => ({ kind: 'evidence', id: evidenceStore.put({ tool: 'composer_market', args: {}, payload }) });
  return { api, evidenceStore, keep };
}

test('an exact Polymarket history is read explicitly once, retains gaps, and reopens without rereading', async t => {
  const calls = [], payload = { kind: 'polymarket_history', token_id: '12345', interval: '1w', source: 'Polymarket CLOB price history', observed_at: 30,
    rows: [{ time: 10, price: 0.3 }, { time: 20, price: null }, { time: 30, price: 0.6 }] };
  // This existing public history tool has no readOnlyHint; the specialized exact-market seam is still a read.
  const { api, evidenceStore, keep } = setup(t, [{ name: 'get_polymarket_price_history',
    inputSchema: { type: 'object', properties: { token_id: { type: 'string' }, interval: { type: 'string' } }, required: ['token_id'], additionalProperties: false },
    handler: async args => { calls.push(args); return payload; } }]);
  const reference = keep({ kind: 'market_reference', venue: 'polymarket', title: 'Fed decision', outcome: 'Yes', token_id: '12345', price: 0.6 });
  const metadata = await api.preview({ reference });
  assert.equal(metadata.visual.series, undefined); assert.equal(metadata.preview_action.label, 'Load price history'); assert.equal(calls.length, 0);
  const loaded = await api.preview({ reference, execute: true });
  assert.deepEqual(calls, [{ token_id: '12345', interval: '1w' }]);
  assert.equal(loaded.visual.title, 'Fed decision'); assert.equal(loaded.visual.series[0].label, 'Yes');
  assert.deepEqual(loaded.visual.series[0].rows, [{ time: 10, value: 30 }, { time: 20, value: null }, { time: 30, value: 60 }]);
  assert.deepEqual(evidenceStore.get(loaded.evidence_id).payload, payload);
  const reopened = await api.preview({ reference, evidence_id: loaded.evidence_id });
  assert.deepEqual(reopened.visual, loaded.visual); assert.equal(calls.length, 1);
  const [selected] = await api.resolveMany([{ reference, evidence_id: loaded.evidence_id }]);
  assert.equal(selected.evidence_id, loaded.evidence_id); assert.equal(selected.visual, undefined); assert.equal(calls.length, 1);
  const another = keep({ kind: 'market_reference', venue: 'polymarket', title: 'Another outcome', token_id: '99999' });
  await assert.rejects(api.preview({ reference: another, evidence_id: loaded.evidence_id }), /does not match/);
  assert.equal(calls.length, 1, 'a mismatched handle cannot cause a replacement live read');
});

test('Kalshi selected evidence loads the exact annotated hourly history and rejects a different ticker', async t => {
  let calls = 0, wrong = false;
  const { api, keep } = setup(t, [{ name: 'get_kalshi_history', annotations: { readOnlyHint: true },
    inputSchema: { type: 'object', properties: { ticker: { type: 'string' }, interval: { type: 'string' }, days: { type: 'integer' } }, required: ['ticker'], additionalProperties: false },
    handler: async args => { calls++; assert.deepEqual(args, { ticker: 'KXFED-26DEC', interval: '1h', days: 7 });
      return { kind: 'kalshi_history', ticker: wrong ? 'KXOTHER-26DEC' : args.ticker, source: 'Kalshi public candlesticks', rows: [{ time: 1, price: 0.45 }, { time: 2, price: 0.5 }] }; } }]);
  const reference = keep({ kind: 'market_reference', venue: 'kalshi', title: 'Fed rate outcome', ticker: 'KXFED-26DEC', price: 0.5 });
  assert.equal((await api.preview({ reference })).preview_action.id, 'market_history'); assert.equal(calls, 0);
  const loaded = await api.preview({ reference, execute: true });
  assert.equal(loaded.visual.kind, 'prediction'); assert.deepEqual(loaded.visual.bounds, [0, 100]); assert.equal(calls, 1);
  wrong = true;
  const rejected = await api.preview({ reference, execute: true });
  assert.equal(rejected.status, 'unavailable'); assert.equal(rejected.visual.series, undefined); assert.equal(calls, 2);
});

test('missing identifiers and unclassified Kalshi handlers cannot trigger a history read', async t => {
  let calls = 0;
  const { api, keep } = setup(t, [{ name: 'get_kalshi_history', handler: () => { calls++; return {}; } },
    { name: 'get_polymarket_price_history', handler: () => { calls++; return {}; } }]);
  for (const payload of [{ kind: 'market_reference', venue: 'kalshi', ticker: 'KXFED-26DEC' },
    { kind: 'market_reference', venue: 'polymarket', token_id: 'not-an-outcome' }, { kind: 'market_reference', title: 'Unknown market' }]) {
    const card = await api.preview({ reference: keep(payload), execute: true });
    assert.equal(card.preview_action, undefined); assert.equal(card.visual.series, undefined);
  }
  assert.equal(calls, 0);
});

test('empty market history stays empty instead of drawing the current quote as a time series', async t => {
  const { api, keep } = setup(t, [{ name: 'get_polymarket_price_history',
    inputSchema: { type: 'object', properties: { token_id: { type: 'string' }, interval: { type: 'string' } } },
    handler: args => ({ kind: 'polymarket_history', token_id: args.token_id, source: 'Polymarket', rows: [] }) }]);
  const reference = keep({ kind: 'market_reference', venue: 'polymarket', title: 'No recorded trades', token_id: '12345', price: 0.5 });
  const card = await api.preview({ reference, execute: true });
  assert.equal(card.visual.series, undefined); assert.match(card.missing[0], /no drawable history/);
});

test('retained series keep full UI points separate from a compact send digest', async t => {
  const { api, evidenceStore } = setup(t, []);
  const payload = { kind: 'price_series', symbol: 'BTC-USD', source: 'Coinbase', rows: Array.from({ length: 500 }, (_, time) => ({ time, close: time + 100 })) };
  const reference = { kind: 'evidence', id: evidenceStore.put({ tool: 'get_series', args: { asset: 'BTC' }, payload }) };
  const card = await api.preview({ reference });
  assert.equal(card.visual.series[0].rows.length, 500);
  assert.equal(card.snapshot.rows.count, 500);
  const [selected] = await api.resolveMany([{ reference }]);
  assert.equal(selected.visual, undefined); assert.equal(selected.snapshot.rows.count, 500);
  assert.ok(JSON.stringify(selected).length < JSON.stringify(card.visual).length);
});
