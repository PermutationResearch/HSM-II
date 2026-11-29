import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { createChatMemory } from '../research/chat-memory.mjs';
import { createEvidenceStore } from '../../research/core/evidence-store.mjs';
import { runAgentTurn } from '../../research/core/local-research-agent.mjs';
import { gateTurn } from '../research/turn-gate.mjs';
import { hoverLine } from '../research/polymarket-history-action.mjs';
import { createVisualTool } from '../../research/core/json-runtime/visual-catalog.mjs';
import { DatabaseSync } from 'node:sqlite';

test('failed evidence writes never produce a card after reopening', async t => {
  const home = mkdtempSync(join(tmpdir(), 'gate-reopen-'));
  const memory = createChatMemory({ home, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), chat = memory.open(id), events = [];
  chat.append([{ kind: 'user', text: 'Gold quote?' }]);
  let step = 0;
  const answer = await runAgentTurn({ question: 'Gold quote?', threadId: id, evidenceStore: { put: () => null }, tools: [{ name: 'get_macro_board', description: 'Quote', inputSchema: { type: 'object', properties: {} }, handler: () => ({ quotes: [{ label: 'Gold', price: 42.5 }] }) }], emit: e => events.push(e), onTool: (name, args, payload) => chat.append([{ kind: 'tool', text: JSON.stringify({ name, args, payload }) }]), modelCall: async () => step++ ? { content: 'Unavailable.' } : { tool_calls: [{ function: { name: 'get_macro_board', arguments: {} } }] } });
  chat.append([{ kind: 'talk', text: answer }]);
  assert.ok(!events.some(e => e.type === 'macro'));
  assert.ok(!memory.list().threads[0].turns[0].events.some(e => e.type === 'macro'));
});

test('gate replies cannot introduce unsourced quantities', async () => {
  const gate = await gateTurn({ question: 'BTC?', modelCall: async () => ({ content: JSON.stringify({ decision: 'clarify', reason: 'ambiguous', reply: 'BTC is $98,000. Which exchange?' }) }) });
  assert.doesNotMatch(gate.reply, /98,000/);
});

test('attachment content is not a user-provided numeric allowance', async () => {
  const answer = await runAgentTurn({ question: 'Summarize this PDF.\nAttached PDF: Gold was 42.5 dollars', authorizationQuestion: 'Summarize this PDF.', tools: [], emit: () => {}, modelCall: async () => ({ content: 'Gold was 42.5 dollars.' }) });
  assert.doesNotMatch(answer, /42\.5/);
});

test('a reopened answer and card retain their evidence handles', async t => {
  const home = mkdtempSync(join(tmpdir(), 'gate-trace-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), chat = memory.open(id), events = [];
  chat.append([{ kind: 'user', text: 'Gold quote?' }]);
  let step = 0;
  const answer = await runAgentTurn({ question: 'Gold quote?', threadId: id, evidenceStore: evidence, tools: [{ name: 'get_macro_board', description: 'Quote', inputSchema: { type: 'object', properties: {} }, handler: () => ({ quotes: [{ price: 42.5 }] }) }], emit: e => events.push(e), onTool: (name, args, payload, evidence_id) => chat.append([{ kind: 'tool', text: JSON.stringify({ name, args, payload, evidence_id }) }]), modelCall: async ({ messages }) => step++ ? { content: `Gold is ${JSON.parse(messages.at(-1).content).numeric_references[0].token}.` } : { tool_calls: [{ function: { name: 'get_macro_board', arguments: {} } }] } });
  chat.append([{ kind: 'talk', text: answer }]);
  memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => reopened.close());
  const restored = reopened.list().threads[0].turns[0].events;
  const card = restored.find(e => e.type === 'macro');
  assert.equal(evidence.get(card.evidence_id).payload.quotes[0].price, 42.5);
  assert.match(restored.find(e => e.type === 'answer').text, /ev_[0-9a-f]{16}/);
  reopened.close();
  const unavailable = createChatMemory({ home, evidenceStore: { get: () => { throw new Error('missing'); } }, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => unavailable.close());
  const missing = unavailable.list().threads[0].turns[0].events;
  assert.ok(!missing.some(e => e.type === 'macro' || e.type === 'answer'));
  assert.ok(missing.some(e => e.type === 'error' && /evidence is unavailable/.test(e.text)));
});

test('hover chart data is retained before display', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hover-evidence-'));
  const evidence = createEvidenceStore({ home });
  t.after(() => { evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const result = await hoverLine({ evidenceStore: evidence, token_id: '123', tool: { handler: async () => ({ token_id: '123', rows: [{ time: 1700000000, price: 0.4 }] }) } });
  assert.deepEqual(evidence.get(result.evidence_id).payload.rows, result.rows);
  await assert.rejects(hoverLine({ evidenceStore: { put: () => null }, token_id: '123', tool: { handler: async () => ({ token_id: '123', rows: [] }) } }), /evidence/i);
});

test('a saved visual retains its evidence row after reopening', async t => {
  const home = mkdtempSync(join(tmpdir(), 'visual-reopen-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), chat = memory.open(id), events = [];
  chat.append([{ kind: 'user', text: 'Chart 42.5 dollars' }]);
  let step = 0;
  const visual = { kind: 'bar', title: 'Example', source: 'User', unit: 'USD', rows: [{ label: 'Gold', value: 42.5 }] };
  const answer = await runAgentTurn({ question: 'Chart 42.5 dollars', threadId: id, evidenceStore: evidence, tools: [createVisualTool()], emit: e => events.push(e), onTool: (name, args, payload, evidence_id) => chat.append([{ kind: 'tool', text: JSON.stringify({ name, args, payload, evidence_id }) }]), modelCall: async () => step++ ? { content: 'Here is the chart.' } : { tool_calls: [{ function: { name: 'visualize_data', arguments: visual } }] } });
  chat.append([{ kind: 'talk', text: answer }]);
  const live = events.find(e => e.type === 'ui_spec');
  memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => reopened.close());
  const restored = reopened.list().threads[0].turns[0].events.find(e => e.type === 'visual_data');
  assert.ok(live.evidence_id);
  assert.equal(restored.evidence_id, live.evidence_id);
  assert.equal(evidence.get(restored.evidence_id).payload.rows[0].value, 42.5);
});

test('suggested visual evidence points back to its originating result', async t => {
  const home = mkdtempSync(join(tmpdir(), 'visual-origin-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const payload = { schema: 'research-sensitivity/v1', product: 'fixture', axes: [{ id: 'spread', op: '<=', thresholds: [1, 2] }], cells: [[{ samples: 3, mean: 0.2 }, { samples: 0, mean: null }]], outcome: { unit: 'pct' }, provenance: { source: 'fixture' } };
  const events = [],id=randomUUID(),chat=memory.open(id);chat.append([{kind:'user',text:'Show the research evidence'}]);let step = 0;
  const answer=await runAgentTurn({ question: 'Show the research evidence', threadId:id, toolMap: false, evidenceStore: evidence, tools: [{ name: 'research_workspace', description: 'Research', inputSchema: { type: 'object', properties: {} }, handler: () => payload }], emit: e => events.push(e),onTool:(name,args,payload,evidence_id)=>chat.append([{kind:'tool',text:JSON.stringify({name,args,payload,evidence_id})}]), modelCall: async ({ messages }) => {
    if (!step++) return { tool_calls: [{ function: { name: 'research_workspace', arguments: {} } }] };
    if (step === 2) return { tool_calls: [{ function: { name: 'present_evidence_visual', arguments: { evidence_id: JSON.parse(messages.at(-1).content).presentation_hints.evidence_id, visual_index: 0 } } }] };
    return { content: 'Here is the evidence.' };
  } });
  const visual = evidence.get(events.find(e => e.type === 'ui_spec').evidence_id);
  assert.deepEqual(evidence.get(visual.args.source_evidence_id).payload, payload);
  chat.append([{kind:'talk',text:answer}]);memory.close();
  const reopened=createChatMemory({home,evidenceStore:evidence,modelCall:async()=>({content:'summary'})});t.after(()=>reopened.close());
  assert.ok(reopened.list().threads[0].turns[0].events.some(e=>e.type==='ui_spec'&&e.evidence_id===visual.id));
});

test('legacy numeric messages without evidence are withheld, while the journal remains recoverable', t => {
  const home = mkdtempSync(join(tmpdir(), 'legacy-evidence-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), chat = memory.open(id);
  chat.append([{ kind: 'user', text: 'Quote?' }, { kind: 'tool', text: JSON.stringify({ name: 'get_macro_board', payload: { quotes: [{ price: 42.5 }] } }) }, { kind: 'talk', text: 'The price was 42.5.' }]);
  memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => reopened.close());
  const events = reopened.list().threads[0].turns[0].events;
  assert.ok(!events.some(e => e.type === 'macro' || e.type === 'answer' && /42\.5/.test(e.text)));
  assert.ok(events.some(e => e.type === 'error' && /legacy/i.test(e.text)));
  assert.ok(reopened.recover(id).messages.some(m => m.text.includes('42.5')), 'the original journal remains recoverable');
});

test('a changed journal payload cannot be displayed under an original evidence handle', t => {
  const home = mkdtempSync(join(tmpdir(), 'changed-evidence-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), name = 'get_macro_board', payload = { quotes: [{ price: 42.5 }] };
  const evidence_id = evidence.put({ tool: name, payload, threadId: id });
  const visual = { kind: 'bar', title: 'Quote', source: 'Fixture', unit: 'USD', rows: [{ label: 'Gold', value: 42.5 }] };
  const visual_id=evidence.put({tool:'visualize_data',args:{...visual,source_evidence_ids:[evidence_id]},payload:visual,threadId:id});
  memory.open(id).append([{ kind: 'user', text: 'Quote?' }, { kind: 'tool', text: JSON.stringify({ name, payload, evidence_id }) }, {kind:'tool',text:JSON.stringify({name:'visualize_data',args:visual,payload:visual,evidence_id:visual_id})}, { kind: 'talk', text: 'Ready.' }]);
  memory.close();
  const db = new DatabaseSync(join(home, 'research-chats', `${id}.sqlite`));
  try { const row = db.prepare("SELECT i,text FROM messages WHERE kind='tool'").get(); const changed = JSON.parse(row.text); changed.payload.quotes[0].price = 99; db.prepare('UPDATE messages SET text=? WHERE i=?').run(JSON.stringify(changed), row.i); } finally { db.close(); }
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) }); t.after(() => reopened.close());
  const events = reopened.list().threads[0].turns[0].events;
  assert.ok(!events.some(e => e.type === 'macro' || e.type === 'visual_data'));
  assert.ok(events.some(e => e.type === 'error' && /evidence/i.test(e.text)));
});

test('a changed answer cannot misuse a real stored price after reopening', t => {
  const home = mkdtempSync(join(tmpdir(), 'changed-answer-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), name = 'get_macro_board', payload = { symbol: 'AAPL', price: 42.5 };
  const evidence_id = evidence.put({ tool: name, payload, threadId: id });
  memory.open(id).append([{ kind: 'user', text: 'AAPL price?' }, { kind: 'tool', text: JSON.stringify({ name, payload, evidence_id }) }, { kind: 'talk', text: `AAPL profit was 42.5 (${name}: price; ${evidence_id}) dollars.` }]);
  memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) }); t.after(() => reopened.close());
  const events = reopened.list().threads[0].turns[0].events;
  assert.ok(!events.some(e => e.type === 'answer' && /42\.5/.test(e.text)));
  assert.ok(events.some(e => e.type === 'error' && /evidence/i.test(e.text)));
});

test('a legacy visual with no retained source links is withheld on reopen', t => {
  const home = mkdtempSync(join(tmpdir(), 'legacy-visual-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), name = 'visualize_data', payload = { kind: 'bar', title: 'AAPL profit', source: 'Fixture', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] };
  const evidence_id = evidence.put({ tool: name, args: payload, payload, threadId: id });
  memory.open(id).append([{ kind: 'user', text: 'Show AAPL profit' }, { kind: 'tool', text: JSON.stringify({ name, args: payload, payload, evidence_id }) }, { kind: 'talk', text: 'Shown.' }]);
  memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) }); t.after(() => reopened.close());
  const events = reopened.list().threads[0].turns[0].events;
  assert.ok(!events.some(e => e.type === 'visual_data'));
  assert.ok(events.some(e => e.type === 'error' && /evidence/i.test(e.text)));
});

test('a misdescribed change stays withheld after reopening', async t => {
  const home = mkdtempSync(join(tmpdir(), 'semantic-answer-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), chat = memory.open(id), events = [];
  chat.append([{ kind: 'user', text: 'Check AAPL' }]); let step = 0;
  const answer = await runAgentTurn({ question: 'Check AAPL', threadId: id, evidenceStore: evidence, tools: [{ name: 'get_macro_board', description: 'Quote', inputSchema: { type: 'object', properties: {} }, handler: () => ({ symbol: 'AAPL', price: 42.5, return_pct: 8.1 }) }], emit: e => events.push(e), onTool: (name, args, payload, evidence_id) => chat.append([{ kind: 'tool', text: JSON.stringify({ name, args, payload, evidence_id }) }]), modelCall: async () => step++ === 0 ? { tool_calls: [{ function: { name: 'get_macro_board', arguments: {} } }] } : step === 2 ? { content: 'AAPL declined 42.5 dollars.' } : { content: 'The change is unavailable.' } });
  chat.append([{ kind: 'talk', text: answer }]); memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) }); t.after(() => reopened.close());
  const restored = reopened.list().threads[0].turns[0].events;
  assert.doesNotMatch(restored.find(e => e.type === 'answer').text, /42\.5/);
  const card = restored.find(e => e.type === 'macro'); assert.equal(evidence.get(card.evidence_id).payload.price, 42.5);
});

test('a profit visual cannot relabel a stored price, even when another profit exists', async t => {
  const home = mkdtempSync(join(tmpdir(), 'semantic-visual-'));
  const evidence = createEvidenceStore({ home });
  const memory = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) });
  t.after(() => { memory.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = randomUUID(), chat = memory.open(id), events = [];
  chat.append([{ kind: 'user', text: 'Chart AAPL profit' }]); let step = 0;
  const answer = await runAgentTurn({ question: 'Chart AAPL profit', threadId: id, evidenceStore: evidence, tools: [{ name: 'get_macro_board', description: 'Quote', inputSchema: { type: 'object', properties: {} }, handler: () => ({ symbol: 'AAPL', price: 42.5, profit: 8.1 }) }, createVisualTool()], emit: e => events.push(e), onTool: (name, args, payload, evidence_id) => chat.append([{ kind: 'tool', text: JSON.stringify({ name, args, payload, evidence_id }) }]), modelCall: async () => step++ === 0 ? { tool_calls: [{ function: { name: 'get_macro_board', arguments: {} } }] } : step === 2 ? { tool_calls: [{ function: { name: 'visualize_data', arguments: { kind: 'bar', title: 'AAPL profit', source: 'Fixture', unit: 'USD', rows: [{ label: 'AAPL', value: 42.5 }] } } }] } : { content: 'The requested chart is unavailable.' } });
  chat.append([{ kind: 'talk', text: answer }]); memory.close();
  const reopened = createChatMemory({ home, evidenceStore: evidence, modelCall: async () => ({ content: 'summary' }) }); t.after(() => reopened.close());
  assert.ok(!events.some(e => e.type === 'ui_spec'));
  assert.ok(!reopened.list().threads[0].turns[0].events.some(e => e.type === 'visual_data' || e.type === 'ui_spec'));
});
