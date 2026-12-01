import test from 'node:test';
import assert from 'node:assert/strict';
import { createComposerThreadResources } from '../research/composer-thread-resources.mjs';

const tool = (i, name, payload, extra = {}) => ({ i, kind: 'tool', text: JSON.stringify({ name, payload, ...extra }) });
function fixture() {
  const memory = new Map([
    ['thread-a', { log: [tool(1, 'read_prices', { private_payload_marker: true }),
      tool(2, 'pdf_attachment', { name: 'Oracle report.pdf', text: 'Current conversation report text', note: '2 pages' }),
      tool(3, 'image_attachment', { name: 'Chart.png', data: 'data:image/png;base64,RAW_IMAGE_BYTES', note: 'Image available for this turn' }),
      tool(4, 'pdf_attachment', undefined, { evidence_id: 'ev_doc_a' })] }],
    ['thread-b', { log: [tool(1, 'pdf_attachment', { name: 'Other conversation.pdf', text: 'OTHER_THREAD_TEXT' })] }],
  ]);
  const records = new Map([
    ['ev_a', { id: 'ev_a', tool: 'read_prices', thread_id: 'thread-a', created_at: 1700000000, payload: { price: 100 } }],
    ['ev_doc_a', { id: 'ev_doc_a', tool: 'pdf_attachment', thread_id: 'thread-a', created_at: 1700000001, payload: { name: 'Retained report.pdf', text: 'Retained current report text', note: '1 page' } }],
    ['ev_b', { id: 'ev_b', tool: 'private_other_thread', thread_id: 'thread-b', created_at: 1700000002, payload: { private: true } }],
  ]);
  const evidenceCalls = [], evidenceStore = { get: id => records.get(id), list: args => { evidenceCalls.push(args); return [...records.values()].filter(row => row.thread_id === args.threadId); } };
  const monitor = [{ product: 'pinechart', checked_at: 1700000000, status: 'observed', stale: false }];
  const resources = createComposerThreadResources({ memoryFor: id => memory.get(id), evidenceStore, monitorStatus: () => monitor });
  return { resources, evidenceCalls, monitor };
}

test('document and retained-evidence discovery stays inside the selected conversation', () => {
  const { resources, evidenceCalls } = fixture();
  const items = resources.list('thread-a');
  assert.deepEqual(items.filter(item => item.type === 'document').map(item => item.title), ['Oracle report.pdf', 'Chart.png', 'Retained report.pdf']);
  assert.deepEqual(items.filter(item => item.type === 'evidence').map(item => item.id), ['ev_a', 'ev_doc_a']);
  assert.deepEqual(evidenceCalls, [{ threadId: 'thread-a', limit: 200 }]);
  assert.ok(!JSON.stringify(items).includes('OTHER_THREAD_TEXT')); assert.ok(!JSON.stringify(items).includes('ev_b'));
  assert.equal(resources.read({ kind: 'document', id: 'thread-b:1' }, 'thread-a'), null);
  assert.equal(resources.read({ kind: 'document', id: 'thread-a:2' }, 'thread-a').text, 'Current conversation report text');
  assert.equal(resources.read({ kind: 'document', id: 'thread-b:1' }, 'thread-b').text, 'OTHER_THREAD_TEXT');
});

test('image attachments expose metadata without raw image bytes, while retained PDFs keep their text', () => {
  const { resources } = fixture();
  const image = resources.read({ kind: 'document', id: 'thread-a:3' }, 'thread-a');
  assert.deepEqual(image, { name: 'Chart.png', note: 'Image available for this turn', kind: 'image', source: 'User attachment' });
  assert.ok(!JSON.stringify(resources.list('thread-a')).includes('RAW_IMAGE_BYTES'));
  const pdf = resources.read({ kind: 'document', id: 'thread-a:4' }, 'thread-a');
  assert.equal(pdf.text, 'Retained current report text'); assert.equal(pdf.source, 'User attachment');
  assert.match(pdf.note, /not independently verified/);
});

test('context-file resources expose current activity and monitor projections without raw tool payloads', () => {
  const { resources, monitor } = fixture();
  const activity = resources.read({ kind: 'context-file', id: '/logs/current.json' }, 'thread-a');
  assert.equal(activity.conversation_id, 'thread-a');
  assert.deepEqual(activity.tools.map(row => row.name), ['read_prices', 'pdf_attachment', 'image_attachment', 'pdf_attachment']);
  assert.ok(!JSON.stringify(activity).includes('private_payload_marker'));
  const state = resources.read({ kind: 'context-file', id: '/state/research-monitor.json' }, 'thread-a');
  assert.deepEqual(state.products, monitor); assert.match(state.note, /not financial authority/);
  assert.equal(resources.read({ kind: 'context-file', id: '/etc/passwd' }, 'thread-a'), null);
});

test('without a selected conversation only the monitor projection is offered, never unscoped evidence', () => {
  const { resources, evidenceCalls } = fixture();
  assert.deepEqual(resources.list().map(item => item.id), ['/state/research-monitor.json']);
  assert.deepEqual(evidenceCalls, []);
  assert.equal(resources.read({ kind: 'context-file', id: '/logs/current.json' }), null);
  assert.deepEqual(evidenceCalls, []);
});
