import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEvidenceStore } from '../core/evidence-store.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

async function turn(store, payload) {
  const events = []; let step = 0, result;
  await runAgentTurn({ question: 'What is the quote?', evidenceStore: store, tools: [{ name: 'get_macro_board', description: 'Fixture', inputSchema: { type: 'object', properties: {} }, handler: () => payload }], emit: event => events.push(event), modelCall: async ({ messages }) => {
    if (!step++) return { tool_calls: [{ function: { name: 'get_macro_board', arguments: {} } }] };
    result = JSON.parse(messages.find(m => m.role === 'tool').content);
    return { content: result.numeric_references?.length ? `Quote: ${result.numeric_references[0].token}.` : 'Quote: 42.5.' };
  } });
  return { result, events };
}

test('numeric references identify the stored result field', async t => {
  const home = mkdtempSync(join(tmpdir(), 'numeric-evidence-'));
  const store = createEvidenceStore({ home });
  t.after(() => { store.close(); rmSync(home, { recursive: true, force: true }); });
  const { result, events } = await turn(store, { source: 'fixture', quotes: [{ price: 42.5 }] });
  const ref = result.numeric_references[0];
  assert.equal(store.get(ref.evidence_id).payload.quotes[0].price, ref.value);
  assert.match(events.find(e => e.type === 'answer').text, /42\.5/);
});

test('a transformed card reference points to its stored view and source', async t => {
  const home = mkdtempSync(join(tmpdir(), 'numeric-card-'));
  const store = createEvidenceStore({ home });
  t.after(() => { store.close(); rmSync(home, { recursive: true, force: true }); });
  const payload = { kind: 'backpack_book', bids: [[40, 2]], asks: [[45, 3]] };
  const { result } = await turn(store, payload);
  const ref = result.numeric_references.find(item => item.path === 'best_bid');
  const view = store.get(ref.evidence_id);
  assert.equal(view.payload.best_bid, 40);
  assert.deepEqual(store.get(view.args.source_evidence_id).payload, payload);
});

test('a failed or refused evidence write cannot authorize a numeric answer', async () => {
  for (const store of [null, { put: () => null }, { put: () => { throw new Error('disk full'); } }]) {
    const { result, events } = await turn(store, { source: 'fixture', quotes: [{ price: 42.5 }] });
    assert.equal(result.numeric_references, undefined);
    assert.doesNotMatch(events.find(e => e.type === 'answer').text, /42\.5/);
    assert.ok(!events.some(e => e.type === 'macro'), 'unstored card is not shown');
  }
});

test('a visual preview is stored before it is shown', async () => {
  const events = [];
  await runAgentTurn({ question: 'Show a chart', tools: [], emit: e => events.push(e), modelCall: async (_input, { onDelta }) => {
    onDelta(JSON.stringify({ name: 'visualize_data', arguments_json: { kind: 'bar', title: 'Quote', source: 'Example', unit: 'USD', rows: [{ label: 'A', value: 1 }] } }));
    return { content: 'No chart.' };
  } });
  assert.ok(!events.some(e => e.type === 'visual_preview'));
});

test('a shown visual preview has a durable evidence row', async t => {
  const home = mkdtempSync(join(tmpdir(), 'visual-evidence-'));
  const store = createEvidenceStore({ home });
  t.after(() => { store.close(); rmSync(home, { recursive: true, force: true }); });
  const events = [];
  await runAgentTurn({ question: 'Show a chart with 1', evidenceStore: store, tools: [], emit: e => events.push(e), modelCall: async (_input, { onDelta }) => {
    onDelta(JSON.stringify({ name: 'visualize_data', arguments_json: { kind: 'bar', title: 'Quote', source: 'Example', unit: 'USD', rows: [{ label: 'A', value: 1 }] } }));
    return { content: 'No chart.' };
  } });
  const preview = events.find(e => e.type === 'visual_preview');
  assert.deepEqual(store.get(preview.evidence_id).payload, preview.data);
});
