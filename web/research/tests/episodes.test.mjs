// The inner loop: per-asset episodes with structured reflections, judged recall by asset, and the desk state as a
// maintained object read at the start of every turn.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, statSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createEpisodes, entityOf, entitiesOfCalls } from '../learning/episodes.mjs';
import { createDeskState, MAX_CHARS } from '../learning/desk-state.mjs';
import { createLearning } from '../learning/index.mjs';

const T0 = 1_794_000_000;
const temp = t => { const d = mkdtempSync(join(tmpdir(), 'ep-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };

test('assets are read from tool arguments and normalized: BTCUSDT, BTC-USD and btc are one asset', () => {
  assert.deepEqual(['BTCUSDT', 'btc-usd', 'BTC_USDC_PERP', 'nvda', 'ETH/USD'].map(entityOf), ['BTC', 'BTC', 'BTC', 'NVDA', 'ETH']);
  assert.equal(entityOf('the'), null);
  assert.equal(entityOf(''), null);
  assert.deepEqual(entitiesOfCalls([{ name: 'get_funding', args: { symbol: 'BTC' } }, { name: 'get_series', args: { asset: 'BTC-USD' } }, { name: 'flow_state', args: { symbol: 'SOLUSDT' } }]), ['BTC', 'SOL']);
});

test('an episode per asset with a structured reflection and its handles; a failed reflection falls back to the record', async t => {
  let clock = T0 * 1000;
  const ep = createEpisodes({ home: temp(t), now: () => clock });
  t.after(() => ep.close());
  const reflected = await ep.record({ threadId: 'a', question: 'Is BTC funding stretched?', calls: [{ name: 'get_funding', args: { symbol: 'BTC' } }], outcome: 'answered', answer: 'Funding is high.', handles: ['ev_1111111111111111', 'ev_1111111111111111'],
    modelCall: async () => ({ content: '{"happened":"Funding on BTC read high across venues.","why":"Longs crowded after the rally.","next":"Check open interest next time."}' }) });
  assert.equal(reflected.length, 1);
  const [e] = ep.forEntity('BTC');
  assert.deepEqual([e.happened, e.why, e.next, e.reflected_by, e.handles], ['Funding on BTC read high across venues.', 'Longs crowded after the rally.', 'Check open interest next time.', 'model', ['ev_1111111111111111']]);
  clock += 1000;
  await ep.record({ question: 'SOL flow?', calls: [{ name: 'flow_state', args: { symbol: 'SOL' } }], outcome: 'unverified', answer: 'x', handles: ['ev_3333333333333333'], modelCall: async () => { throw new Error('quota'); } });
  assert.deepEqual(await ep.record({ question: 'ETH?', calls: [{ name: 'get_funding', args: { symbol: 'ETH' } }], outcome: 'answered', answer: 'x' }), [], 'no provenance, no entry: a turn without evidence handles leaves no episode');
  assert.equal(ep.forEntity('SOL')[0].reflected_by, 'record');
  assert.match(ep.forEntity('SOL')[0].happened, /ran flow_state; unverified/);
  assert.deepEqual(await ep.record({ question: 'hello', calls: [{ name: 'source_health', args: {} }], outcome: 'answered' }), [], 'no asset, no episode');
});

test('recall by asset: the judge admits what bears on the question; the same conversation and a failed judge bring nothing', async t => {
  const ep = createEpisodes({ home: temp(t), now: () => T0 * 1000 });
  t.after(() => ep.close());
  for (const [thread, q] of [['a', 'BTC funding'], ['b', 'BTC basis'], ['c', 'ETH funding']]) await ep.record({ threadId: thread, question: q, calls: [{ name: 'get_funding', args: { symbol: q.split(' ')[0] } }], outcome: 'answered', handles: [`ev_${thread.repeat(16)}`] });
  let seen;
  const judge = async (question, candidates) => { seen = candidates; return { admitted: candidates.filter(c => c.question.includes('funding')), why: 'funding only' }; };
  const r = await ep.recallFor('What is BTC funding doing now?', { judge, threadId: 'b' });
  assert.equal(seen.length, 1, 'only BTC episodes from other conversations are proposed');
  assert.deepEqual([r.proposed, r.admitted.length], [1, 1]);
  assert.match(r.text, /BTC .*Evidence: ev_aaaaaaaaaaaaaaaa/);
  assert.match(r.text, /zoom_evidence any handle/);
  const failed = await ep.recallFor('BTC?', { judge: async () => { throw new Error('down'); } });
  assert.deepEqual([failed.text, failed.admitted], [null, []], 'a failed judge admits nothing rather than everything');
  assert.equal((await ep.recallFor('What about DOGE?', { judge })).text, null);
});

test('model-requested asset memory uses the request-bound judge and excludes the current conversation', async t => {
  const learning = createLearning({home: temp(t), now: () => T0 * 1000});
  t.after(() => learning.close());
  for (const [threadId, question] of [['old', 'BTC funding'], ['current', 'BTC basis']]) {
    await learning.episodes.record({threadId, question, calls: [{name: 'get_funding', args: {symbol: 'BTC'}}], outcome: 'answered', handles: [`ev_${threadId === 'old' ? 'a' : 'b'}${'0'.repeat(15)}`]});
  }
  let seen;
  const bound = learning.tools({question: 'Which earlier BTC finding matters?', threadId: 'current', judge: async (question, candidates) => {
    seen = {question, candidates}; return {admitted: [], why: 'not relevant'};
  }}).find(t => t.name === 'asset_memory');
  const denied = await bound.handler({entity: 'BTC'});
  assert.deepEqual(denied.episodes, [], 'a rejecting judge cannot be bypassed by calling the memory tool');
  assert.equal(seen.question, 'Which earlier BTC finding matters?');
  assert.equal(seen.candidates.length, 1, 'the current conversation is already available through its own history');
  const admitted = await learning.tools({question: 'Recall BTC funding.', threadId: 'current', judge: async (_q, candidates) => ({admitted: candidates, why: 'relevant funding'})})
    .find(t => t.name === 'asset_memory').handler({entity: 'BTC'});
  assert.equal(admitted.episodes.length, 1);
  assert.equal(admitted.episodes[0].thread_id, 'old');
  assert.deepEqual(admitted.episodes[0].handles, ['ev_a000000000000000']);
  assert.equal(learning.episodes.forEntity('BTC').length, 2, 'filtering context never deletes history');
});

test('unbound or failing asset-memory judges release no stored episodes', async t => {
  const ep = createEpisodes({home: temp(t), now: () => T0 * 1000});
  t.after(() => ep.close());
  await ep.record({threadId: 'old', question: 'BTC funding', calls: [{name: 'get_funding', args: {symbol: 'BTC'}}], outcome: 'answered', handles: ['ev_a000000000000000']});
  const unbound = await ep.tools()[0].handler({entity: 'BTC'});
  assert.deepEqual(unbound.episodes, []);
  assert.equal(unbound.gate.status, 'unbound');
  const failed = await ep.tools({question: 'BTC funding?', judge: async () => {throw Error('fixture unavailable');}})[0].handler({entity: 'BTC'});
  assert.deepEqual(failed.episodes, []);
  assert.equal(failed.gate.status, 'failed');
  assert.equal(ep.forEntity('BTC').length, 1);
});

test('current-conversation episodes cannot fill the bounded cross-conversation lookup window', async t => {
  let clock = T0 * 1000;
  const ep = createEpisodes({home: temp(t), now: () => clock});
  t.after(() => ep.close());
  for (const threadId of ['old', ...Array(9).fill('current')]) {
    await ep.record({threadId, question: 'BTC funding', calls: [{name: 'get_funding', args: {symbol: 'BTC'}}], outcome: 'answered', handles: ['ev_a000000000000000']});
    clock += 1000;
  }
  const result = await ep.tools({question: 'Recall BTC funding.', threadId: 'current', judge: async (_q, candidates) => ({admitted: candidates, why: 'relevant'})})[0].handler({entity: 'BTC', limit: 1});
  assert.equal(result.episodes.length, 1);
  assert.equal(result.episodes[0].thread_id, 'old', 'the limit applies after excluding this conversation');
  assert.equal(ep.forEntity('BTC', 20).length, 10);
});

test('the desk state stores only what would vanish: derived entries with evidence status; counts are read live; runs are links; bounded', t => {
  let clock = T0 * 1000;
  const home = temp(t), counts = { active_watches: 2, unseen_alerts: 1, open_ideas: 3, flow_crossings_1h: 7 };
  const s = createDeskState({ home, summaries: () => counts, now: () => clock });
  assert.equal(s.text(), null, 'nothing yet');
  s.update({ question: 'Is BTC funding stretched?', outcome: 'answered', entities: ['BTC'], handles: ['ev_1111111111111111'], trace_id: 't1' });
  assert.throws(() => s.note({ key: 'plan:BTC', kind: 'plan', text: 'Check OI next', evidence: [] }), /no provenance, no entry/);
  s.note({ key: 'plan:BTC', kind: 'plan', text: 'BTC: check open interest next', evidence: ['ev_1111111111111111'] });
  s.note({ key: 'trigger:flow-v1:x:5m', kind: 'rule', status: 'confirmed', text: 'flow-v1:x:5m has held', evidence: ['trigger:flow-v1:x:5m'] });
  clock += 30 * 60_000;
  counts.active_watches = 5;
  const text = s.text();
  assert.match(text, /^Desk state \(derived; prices, books and balances are re-fetched, never remembered\)\. Now: 5 watches, 1 unseen alerts, 3 open ideas, 7 flow crossings in the last hour\./, 'counts are read live, not remembered');
  assert.ok(text.indexOf('Confirmed (graded):') < text.indexOf('Not yet confirmed:'), 'confirmed entries come first');
  assert.match(text, /- \[plan, unconfirmed\] BTC: check open interest next \(ev_1111111111111111\)/);
  assert.match(text, /"Is BTC funding stretched\?" → answered \[ev_1111111111111111\]/);
  assert.equal(JSON.parse(readFileSync(join(home, 'desk-state.json'), 'utf8')).counts, undefined, 'no counts on disk');
  s.demote('plan:BTC', 'stale');
  assert.match(s.text(), /Archived: 1 entries/);
  for (let i = 0; i < 40; i++) s.note({ key: `plan:A${i}`, kind: 'plan', text: `A${i}: ${'x'.repeat(150)}`, evidence: [`ev_${String(i).padStart(16, '0')}`] });
  for (let i = 0; i < 40; i++) s.update({ question: `question number ${i} ${'x'.repeat(100)}`, outcome: 'answered', entities: [`A${i}`], handles: [`ev_${String(i).padStart(16, '0')}`] });
  assert.ok(s.text().length <= MAX_CHARS, `${s.text().length} chars`);
  assert.match(s.text(), /flow-v1:x:5m has held/, 'confirmed entries survive the bound');
  assert.ok((s.text().match(/ev_[0-9a-f]*/g) ?? []).every(h => h.length === 19), 'bounding drops whole lines; it never cuts a handle in half');
  assert.equal(statSync(join(home, 'desk-state.json')).mode & 0o777, 0o600);
  assert.equal(createDeskState({ home, now: () => clock }).entries().length, 41, 'the state survives a restart');
});

test('a turn starts from the state and judged episodes, and leaves an episode and an updated state', async t => {
  const home = temp(t), learning = createLearning({ home, jobs: { start: () => null }, summaries: () => ({ open_ideas: 1 }), now: () => T0 * 1000 });
  t.after(() => learning.close());
  assert.equal((await learning.contextFor({ question: 'BTC?', threadId: 'x' })).text, null);
  await learning.afterTurn({ threadId: 'x', question: 'BTC funding?', calls: [{ name: 'get_funding', args: { symbol: 'BTC' } }], outcome: 'answered', answer: 'ok', handles: ['ev_2222222222222222'] });
  const next = await learning.contextFor({ question: 'And BTC basis?', threadId: 'y', judge: async (q, c) => ({ admitted: c, why: 'same asset' }) });
  assert.match(next.text, /^Desk state/);
  assert.match(next.text, /Asset memory from earlier conversations/);
  assert.match(next.text, /ev_2222222222222222/);
  assert.ok(learning.tools().some(x => x.name === 'asset_memory'));
});
