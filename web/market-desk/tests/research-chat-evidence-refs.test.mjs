// Chat tool rows by evidence handle (2026-11-10): a tool row whose exact result the evidence store holds is written
// as {name, args, evidence_id} and read back byte for byte, so each result is kept once. What the model, the sidebar,
// the memory desk and the learning layer read is unchanged; rows the store cannot vouch for stay inline.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createChatMemory } from '../research/chat-memory.mjs';
import { researchFiles } from '../research/research-backup.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { createMemoryDesk } from '../../research/core/memory-desk.mjs';
import { createTurnTraces } from '../../research/learning/turn-traces.mjs';

const id = 'c1504cdd-152e-4544-90ef-fad4f0fc516a', modelCall = async () => ({ content: 'summary' });
const args = { symbol: 'BTC' }, payload = { kind: 'perp_funding', venue: 'hyperliquid', crossings: [{ trigger: 'funding-flip:BTC' }], history: Array.from({ length: 400 }, (_, i) => ({ time: 1_700_000_000 + i * 3600, rate: 0.0001 * (i % 7) })) };
const row = JSON.stringify({ name: 'get_funding', args, payload });
const home = t => { const dir = mkdtempSync(join(tmpdir(), 'chat-ev-')); t.after(() => rmSync(dir, { recursive: true, force: true })); return dir; };
const stored = dir => { const db = new DatabaseSync(join(dir, 'research-chats', `${id}.sqlite`), { readOnly: true }); try { return db.prepare("SELECT text FROM messages WHERE kind='tool' ORDER BY i").all().map(r => r.text); } finally { db.close(); } };
function thread(dir, evidence, rows) {
  const store = createChatMemory({ home: dir, modelCall, evidence }), memory = store.open(id);
  memory.append([{ kind: 'user', text: 'BTC funding?' }, ...rows.map(text => ({ kind: 'tool', text })), { kind: 'talk', text: 'See the card.' }]);
  return { store, memory };
}

test('a result the store holds is written as its handle and read back whole', async t => {
  const dir = home(t), evidence = createEvidenceStore({ home: dir }), handle = evidence.put({ tool: 'get_funding', args, payload, threadId: id });
  const { store, memory } = thread(dir, evidence, [row]);
  assert.equal(memory.log[1].text, row, 'the live log holds the full row');
  await memory.settle(); store.close();
  const [raw] = stored(dir);
  assert.deepEqual(JSON.parse(raw), { name: 'get_funding', args, evidence_id: handle }, 'the chat file holds the handle, not the payload');
  assert.ok(raw.length * 20 < row.length, `${raw.length} bytes stored for a ${row.length}-byte row`);
  const reopened = createChatMemory({ home: dir, modelCall, evidence }); t.after(() => reopened.close());
  assert.equal(reopened.open(id).log[1].text, row, 'reopening restores the exact text the model and summaries read');
  assert.equal(reopened.list().threads.find(x => x.id === id).turns.length, 1, 'the sidebar lists the thread');
});

test('rows the store cannot vouch for stay inline: errors and unstored results', async t => {
  const dir = home(t), evidence = createEvidenceStore({ home: dir, maxBytes: 200 });
  const failed = JSON.stringify({ name: 'get_funding', args, payload: { error: 'venue timeout' } });
  const unstored = JSON.stringify({ name: 'save_label_forest', args: { id: 'x' }, payload: { saved: true } });
  const { store, memory } = thread(dir, evidence, [failed, unstored, row]);
  await memory.settle(); store.close();
  assert.deepEqual(stored(dir), [failed, unstored, row]);
});

test('a large result spills to durable evidence and its chat handle reopens whole', async t => {
  const dir = home(t), evidence = createEvidenceStore({ home: dir, maxBytes: 200 });
  const handle = evidence.put({ tool: 'get_funding', args, payload });
  assert.match(handle, /^ev_/);
  const { store, memory } = thread(dir, evidence, [row]);
  await memory.settle(); store.close(); evidence.close();
  assert.deepEqual(JSON.parse(stored(dir)[0]), { name: 'get_funding', args, evidence_id: handle });
  const retained = createEvidenceStore({ home: dir, maxBytes: 200 }); t.after(() => retained.close());
  const reopened = createChatMemory({ home: dir, modelCall, evidence: retained }); t.after(() => reopened.close());
  assert.deepEqual(retained.get(handle).payload, payload);
  assert.equal(reopened.open(id).log[1].text, row);
});

test('old inline rows and threads written without a store read as before', async t => {
  const dir = home(t), { store, memory } = thread(dir, null, [row]);
  await memory.settle(); store.close();
  assert.deepEqual(stored(dir), [row], 'no store: rows are stored inline');
  const evidence = createEvidenceStore({ home: dir }); evidence.put({ tool: 'get_funding', args, payload });
  const reopened = createChatMemory({ home: dir, modelCall, evidence }); t.after(() => reopened.close());
  assert.equal(reopened.open(id).log[1].text, row, 'an inline row is never rewritten');
});

test('a handle the store no longer has reads as an unavailable result, and the thread still loads', async t => {
  const dir = home(t), evidence = createEvidenceStore({ home: dir }); evidence.put({ tool: 'get_funding', args, payload });
  const { store, memory } = thread(dir, evidence, [row]);
  await memory.settle(); store.close();
  const elsewhere = createEvidenceStore({ home: home(t) }), reopened = createChatMemory({ home: dir, modelCall, evidence: elsewhere }); t.after(() => reopened.close());
  const value = JSON.parse(reopened.open(id).log[1].text);
  assert.equal(value.payload.kind, 'evidence_unavailable');
  assert.equal(value.payload.error, undefined, 'not reported as a failed tool call');
  assert.equal(reopened.list().threads.find(x => x.id === id).turns.length, 1);
});

test('the memory desk and the learning layer read a packed row whole; backups carry the evidence it points to', async t => {
  const dir = home(t), evidence = createEvidenceStore({ home: dir }); evidence.put({ tool: 'get_funding', args, payload });
  const { store, memory } = thread(dir, evidence, [row]);
  await memory.settle(); store.close();
  const desk = createMemoryDesk({ home: dir }); t.after(() => desk.close());
  const pin = desk.pinEvidence({ thread_id: id, message: 1, title: 'Funding' });
  assert.deepEqual(desk.readPin({ id: pin.pin.id }).payload, payload, 'a pin keeps the full result, opening the evidence store itself');
  const traces = createTurnTraces({ home: dir }); t.after(() => traces.close());
  const traced = traces.historical().find(x => x.id === `${id}:0`);
  assert.deepEqual(traced?.tools, [{ name: 'get_funding', error: false }]);
  assert.deepEqual(traced?.refs, [{ trigger: 'funding-flip:BTC' }], 'the learning layer still sees the trigger keys inside the result');
  assert.ok(researchFiles(dir).some(([path]) => path === 'evidence.sqlite'), 'a backup includes evidence.sqlite');
});
