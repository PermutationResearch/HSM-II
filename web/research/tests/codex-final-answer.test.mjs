// Codex labels each agent message commentary or final_answer. gpt-6-luna often sends a progress line ("I'll check…")
// or a draft of its JSON as commentary before the schema-bound final_answer; reading both as one text broke the parse
// on 9 of 15 recorded turns (2026-11-10). Only the final answer is the reply, and commentary never reaches the preview.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, chmodSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { codexStreamingModelCall } from '../models/streaming-models.mjs';

const answer = JSON.stringify({ content: '', tool_calls: [{ name: 'search_kalshi', arguments_json: '{"query":"Fed cut"}' }] });
function fakeCodex(t, commentary, finalText = answer) {
  const dir = mkdtempSync(join(tmpdir(), 'codex-final-')), bin = join(dir, 'codex');
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const events = [
    { method: 'item/started', params: { item: { type: 'agentMessage', id: 'c1', phase: 'commentary', text: '' } } },
    ...[...commentary].map(ch => ({ method: 'item/agentMessage/delta', params: { itemId: 'c1', delta: ch } })),
    { method: 'item/completed', params: { item: { type: 'agentMessage', id: 'c1', phase: 'commentary', text: commentary } } },
    { method: 'item/started', params: { item: { type: 'agentMessage', id: 'f1', phase: 'final_answer', text: '' } } },
    ...[finalText.slice(0, 20), finalText.slice(20)].map(delta => ({ method: 'item/agentMessage/delta', params: { itemId: 'f1', delta } })),
    { method: 'item/completed', params: { item: { type: 'agentMessage', id: 'f1', phase: 'final_answer', text: finalText } } },
    { method: 'turn/completed', params: { turn: { status: 'completed' } } },
  ];
  writeFileSync(bin, `#!/usr/bin/env node
let buf='';process.stdin.on('data',c=>{buf+=c;let i;while((i=buf.indexOf('\\n'))>=0){const m=JSON.parse(buf.slice(0,i));buf=buf.slice(i+1);
if(m.id===1)console.log(JSON.stringify({id:1,result:{}}));if(m.id===2)console.log(JSON.stringify({id:2,result:{thread:{id:'t'},model:'fixture'}}));
if(m.id===3)for(const e of ${JSON.stringify(events)})console.log(JSON.stringify(e));}});
`);
  chmodSync(bin, 0o755);
  return bin;
}

for (const [label, commentary] of [['a progress line', 'I’ll search Kalshi for the December Fed-cut market.'], ['a draft of the JSON', `${answer} (no schema)\n`]]) {
  test(`a turn with ${label} as commentary parses its final answer`, async t => {
    const deltas = [], reply = await codexStreamingModelCall({ messages: [], tools: [] }, { command: fakeCodex(t, commentary), onDelta: d => deltas.push(d) });
    assert.equal(reply.tool_calls[0].function.name, 'search_kalshi');
    assert.deepEqual(reply.tool_calls[0].function.arguments, { query: 'Fed cut' });
    assert.equal(deltas.join(''), answer, 'only the final answer streams to the preview');
  });
}

// "Unexpected non-whitespace character after JSON": the final answer itself carried text after its JSON (2026-11-11).
test('a final answer with text after its JSON is read up to the end of the JSON value', async t => {
  const reply = await codexStreamingModelCall({ messages: [], tools: [] }, { command: fakeCodex(t, 'Checking.', `${answer} (no schema)\n`), onDelta: () => {} });
  assert.equal(reply.tool_calls[0].function.name, 'search_kalshi');
});

for (const finalText of ['{"content":"unfinished","tool_calls":[]', '{"content":"unfinished","tool_calls":[']) {
  test(`an unfinished final envelope is refused: ${finalText}`, async t => {
    await assert.rejects(codexStreamingModelCall({ messages: [], tools: [] }, { command: fakeCodex(t, 'Checking.', finalText) }), error => error.code === 'INCOMPLETE_JSON');
  });
}
