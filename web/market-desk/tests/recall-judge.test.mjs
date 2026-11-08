// Judge-gated recall: keyword search proposes earlier runs, one low-effort judge call admits the relevant ones, and only
// those reach the model; the judge never sees stored results, and a failed or absent judge falls back openly.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createRecallJudge, judgePrompt, parseVerdict } from '../research/recall-judge.mjs';
import { createMemoryDesk } from '../research/memory-desk.mjs';

function deskWithRuns(t) {
  const home = mkdtempSync(join(tmpdir(), 'judge-')), chats = join(home, 'research-chats');
  mkdirSync(chats, { recursive: true });
  const db = new DatabaseSync(join(chats, '11111111-2222-4333-8444-555555555555.sqlite'));
  db.exec('CREATE TABLE messages (i INTEGER PRIMARY KEY, kind TEXT NOT NULL, text TEXT NOT NULL, size INTEGER NOT NULL, date TEXT NOT NULL, entry INTEGER)');
  let i = 0;
  const add = (kind, text) => db.prepare('INSERT INTO messages VALUES (?, ?, ?, ?, ?, NULL)').run(++i, kind, text, text.length, `2026-11-0${Math.min(i, 9)}T10:00:00.000Z`);
  for (const [q, tool, args] of [['SOL funding today?', 'get_funding', { symbol: 'SOL' }], ['SOL price chart', 'get_series', { asset: 'SOL' }], ['ETH funding', 'get_funding', { symbol: 'ETH' }], ['Is SOL funding extreme?', 'get_funding', { symbol: 'SOL', days: 30 }]]) {
    add('user', q); add('tool', JSON.stringify({ name: tool, args, payload: { kind: 'secret_payload_marker', value: 42 } }));
  }
  db.close();
  const memory = createMemoryDesk({ home });
  t.after(() => { memory.close(); rmSync(home, { recursive: true, force: true }); });
  return memory;
}

test('the verdict parser keeps valid in-range indices and rejects anything else', () => {
  assert.deepEqual(parseVerdict('Sure: {"admit":[0,2,2,9,-1,"1"],"why":"SOL funding"}', 3), { admit: [0, 2], why: 'SOL funding' });
  assert.equal(parseVerdict('admit 0 and 2', 3), null);
  assert.equal(parseVerdict('{"keep":[1]}', 3), null);
});

test('the judge sees questions, tools and arguments, never stored results, and is asked at low effort', async () => {
  const prompt = judgePrompt('SOL funding history', [{ question: 'SOL funding today?', tool: 'get_funding', args: { symbol: 'SOL' }, result: { kind: 'secret_payload_marker' } }]);
  assert.doesNotMatch(JSON.stringify(prompt), /secret_payload_marker/);
  let options;
  const judge = createRecallJudge(async (input, o) => { options = o; return { content: '{"admit":[0],"why":"same coin"}' }; });
  const v = await judge('SOL funding history', [{ question: 'q', tool: 'get_funding', args: {} }]);
  assert.equal(options.effort, 'low');
  assert.deepEqual([v.admitted.length, v.judged, v.why], [1, true, 'same coin']);
});

test('only admitted runs reach the model, with the gate counts; a failed or absent judge passes the top keyword hits and says so', async t => {
  const memory = deskWithRuns(t);
  const seen = [];
  const judge = createRecallJudge(async input => { const text = input.messages[1].content; seen.push(text); const admit = [...text.matchAll(/^\[(\d+)\].*"symbol":"SOL"/gm)].map(m => Number(m[1])); return { content: JSON.stringify({ admit, why: 'SOL funding runs' }) }; });
  const tool = memory.tools({ question: 'What did we find on SOL funding?', judge }).find(x => x.name === 'recall_runs');
  const r = await tool.handler({ query: 'funding' });
  assert.equal(r.gate.judged, true);
  assert.equal(r.gate.candidates, 3, 'three funding runs proposed');
  assert.equal(r.runs.length, 2);
  assert.ok(r.runs.every(x => x.args.symbol === 'SOL'));
  assert.match(seen[0], /New question: "What did we find on SOL funding\?"/);
  const broken = memory.tools({ question: 'q', judge: async () => { throw new Error('quota'); } }).find(x => x.name === 'recall_runs');
  const b = await broken.handler({ query: 'funding' });
  assert.deepEqual([b.gate.judged, b.runs.length], [false, 3]);
  assert.match(b.gate.why, /judge failed \(quota\)/);
  const none = await memory.tools({}).find(x => x.name === 'recall_runs').handler({ query: 'sol' });
  assert.equal(none.gate.judged, false);
  assert.match(none.gate.why, /no judge/);
});
