import test from 'node:test';
import assert from 'node:assert/strict';
import { referencePreviewModel } from '../ui/reference-preview-model.mjs';

const history = { title: 'Price history', unit: 'USD', series: [{ id: 'price', label: 'Price', rows: [{ time: 1800000000, value: 120 }, { time: 1800003600, value: 124 }] }] };
const card = visual => ({ title: 'Example company', snapshot: { source: 'Retained provider' }, visual });

test('pricing and guidance questions do not substitute an unrelated price chart', () => {
  const preview = referencePreviewModel(card(history), { question: 'Explain pricing and guidance' });
  assert.equal(preview.mode, 'unavailable');
  assert.match(preview.unavailable, /pricing or guidance/);
  assert.equal(referencePreviewModel(card(history), { question: 'Explain the price move' }).mode, 'chart');
});

test('a relevant excerpt takes priority over unrelated financial history', () => {
  const preview = referencePreviewModel(card({ ...history, document: { title: 'Conference transcript', excerpt: 'Guidance reflects the new pricing plan.' } }), { question: 'What changed in pricing?' });
  assert.equal(preview.mode, 'document');
  assert.equal(preview.excerpt, 'Guidance reflects the new pricing plan.');
});

test('comparison previews select relevant source rows beyond the first three records', () => {
  const preview = referencePreviewModel(card({ tables: [{ id: 'topics', title: 'Conference notes', columns: [{ key: 'topic', label: 'Topic' }, { key: 'text', label: 'Comment' }], rows: [{ topic: 'Hiring', text: 'Stable' }, { topic: 'Offices', text: 'No change' }, { topic: 'Products', text: 'Launch' }, { topic: 'Pricing', text: 'New subscription prices' }] }] }), { question: 'Explain pricing' });
  assert.equal(preview.mode, 'table');
  assert.deepEqual(preview.table.rows, [{ topic: 'Pricing', text: 'New subscription prices' }]);
});

test('market quote previews keep cents and actual provider attribution', () => {
  const preview = referencePreviewModel({ title: 'Market', source: 'composer_market', snapshot: { kind: 'market_reference', price: .42, outcome: 'Yes', source: 'Polymarket' }, visual: { source: 'Polymarket', fields: [] } });
  assert.equal(preview.metrics[0].value, 42);
  assert.equal(preview.metrics[0].unit, '¢');
  assert.equal(preview.source, 'Polymarket');
});

test('nested saved-watch identity and status remain visible without showing the full record', () => {
  const preview = referencePreviewModel({ title: 'Watch', snapshot: { kind: 'watch_status', watch: { name: 'Funding alert', status: 'active' } }, visual: { fields: [], tables: [] } });
  assert.equal(preview.entity, 'Funding alert');
  assert.equal(preview.status.state, 'active');
  assert.equal(preview.mode, 'status');
});

test('empty retained data does not produce a chart or a fabricated metric', () => {
  const preview = referencePreviewModel(card({ fields: [], tables: [], coverage: { empty_records: true } }));
  assert.equal(preview.hasObservations, false);
  assert.equal(preview.graph, undefined);
  assert.deepEqual(preview.metrics, []);
});
