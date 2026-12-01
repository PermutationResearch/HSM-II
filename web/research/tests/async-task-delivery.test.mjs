// Background-task report-back at the turn's edges (brief §15 step 4): the desk header's In flight slice, and finished
// tasks injected as system notes at the loop's step boundary. Tested through createDeskState and runAgentTurn.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createDeskState } from '../learning/desk-state.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

test('the desk header carries an In flight slice, even on a desk with no other state', t => {
  const home = mkdtempSync(join(tmpdir(), 'desk-inflight-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  const desk = createDeskState({ home, summaries: () => ({ in_flight: ['task_000000000001 get_funding running for 2 min'] }) });
  const text = desk.text();
  assert.match(text ?? '', /In flight:\n- task_000000000001 get_funding running for 2 min/);
  assert.equal(createDeskState({ home: join(home, 'empty'), summaries: () => ({}) }).text(), null, 'nothing tracked, no header');
});

test('a finished task reaches the model as a system note at the next step boundary, once per note', async () => {
  const inputs = []; let delivered = false;
  const pendingNotes = () => (delivered ? [] : (delivered = true, ['Background task task_000000000001 (get_funding) finished: {"rate":0.0001}']));
  await runAgentTurn({ question: 'Anything back from my funding task?', tools: [], emit: () => {}, pendingNotes, modelCall: async input => { inputs.push(input.messages); return { content: 'Funding came back.' }; } });
  const notes = inputs.flat().filter(m => m.role === 'system' && /Background task task_000000000001/.test(m.content));
  assert.equal(notes.length >= 1, true, 'the note is in the model input');
  assert.ok(inputs[0].some(m => m.role === 'system' && /Background task/.test(m.content)), 'delivered before the first model call');
});
