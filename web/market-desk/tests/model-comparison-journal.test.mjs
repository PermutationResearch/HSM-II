import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { createChatMemory } from '../research/chat-memory.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';

test('a saved model comparison reopens with its verified recorded result', () => {
  const home = mkdtempSync(join(tmpdir(), 'model-comparison-journal-'));
  const evidenceStore = createEvidenceStore({ home });
  const store = createChatMemory({ home, evidenceStore, modelCall: async () => ({ content: 'summary' }) });
  try {
    const id = 'c407a306-cb3d-4726-bc7c-6572bb8b37cf';
    const payload = { kind: 'model_comparison', results: [{ id: 'a', status: 'answered', answer: 'A view.' }], note: 'Unverified.' };
    const args = { providers: ['a', 'b'] };
    const evidence_id = evidenceStore.put({ tool: 'compare_models', args, payload, threadId: id });
    store.open(id).append([{ kind: 'user', text: 'Explain' }, { kind: 'tool', text: JSON.stringify({ name: 'compare_models', args, payload, evidence_id }) }, { kind: 'talk', text: 'Model comparison complete. Responses are unverified.' }]);
    const events = store.list().threads[0].turns[0].events;
    assert.deepEqual(events.find(event => event.name === 'compare_models')?.data, payload);
    assert.ok(events.some(event => event.type === 'answer'));
  } finally { store.close(); evidenceStore.close(); rmSync(home, { recursive: true, force: true }); }
});
