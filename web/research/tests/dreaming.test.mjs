// Dreaming: episodes corrected against the turn records and the evidence store, graded results turned into confirmed
// rules and traps, recent next steps into unconfirmed plans, ungrounded and stale entries demoted with a link, the
// policy cycle gated by the critic, and the reflection instruction revised only through a replay gate. Also the memory
// guidance that steers weaker fallback models more explicitly.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createDreaming } from '../learning/dream.mjs';
import { createEpisodes, REFLECTION_PROMPT } from '../learning/episodes.mjs';
import { createDeskState } from '../learning/desk-state.mjs';
import { createTurnTraces } from '../learning/turn-traces.mjs';
import { createPolicyStore } from '../learning/policy-store.mjs';
import { memoryGuidance } from '../learning/index.mjs';

const T0 = 1_794_000_000;
const temp = t => { const d = mkdtempSync(join(tmpdir(), 'dream-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };

function world(t, { clock, triggers = [], hypotheses = [], held = () => true, modelCall = null, critic = null, loop = null, stances = [] }) {
  const home = temp(t), now = () => clock.ms;
  const policy = createPolicyStore({ home, now }), traces = createTurnTraces({ home, now }), deskState = createDeskState({ home, now });
  const episodes = createEpisodes({ home, now, prompt: () => policy.active().prompts.reflection?.text ?? REFLECTION_PROMPT });
  const dreaming = createDreaming({ home, episodes, traces, deskState, policy, modelCall, critic, loop, now,
    evidence: { get: id => { if (!held(id)) throw new Error('gone'); return {}; } },
    reputation: { reputation: () => ({ triggers }) },
    handoffs: { recentStances: () => stances },
    research: { list: () => ({ hypotheses }), grade: async ({ id }) => ({ status: hypotheses.find(h => h.id === id).status }) } });
  t.after(() => { policy.close(); traces.close(); episodes.close(); });
  return { home, policy, traces, deskState, episodes, dreaming };
}

test('correct: an episode the turn record contradicts is fixed, a handle the store lost is dropped, and both are recorded', async t => {
  const clock = { ms: T0 * 1000 };
  const w = world(t, { clock, held: id => id !== 'ev_gone000000000000' });
  const tr = w.traces.begin({ threadId: 'th', question: 'BTC funding?' }); tr.observe({ type: 'tool_progress', tool: 'get_funding', status: 'running' }); tr.end({ answer: 'I could not verify the model’s numerical summary.' });
  await w.episodes.record({ threadId: 'th', question: 'BTC funding?', calls: [{ name: 'get_funding', args: { symbol: 'BTC' } }], outcome: 'answered', answer: 'x', handles: ['ev_1111111111111111', 'ev_gone000000000000'] });
  const out = await w.dreaming.dream({ improve: false });
  assert.deepEqual(out.corrected.map(c => [c.outcome, c.handles]), [['unverified', ['ev_1111111111111111']]]);
  const [e] = w.episodes.forEntity('BTC');
  assert.deepEqual([e.outcome, e.handles], ['unverified', ['ev_1111111111111111']]);
  assert.match(JSON.parse(e.corrected).why, /turn record and the evidence store/);
});

test('derive and demote: graded results become confirmed rules and traps, next steps unconfirmed plans; lost ground and staleness demote with a link', async t => {
  const clock = { ms: T0 * 1000 };
  const triggers = [{ trigger: 'flow-v1:a:5m', lifecycle: { status: 'promoted', hits: 16, n: 20, base: 0.4 } }, { trigger: 'flow-v1:b:5m', lifecycle: { status: 'deprecated', hits: 3, n: 20, base: 0.45 } }, { trigger: 'flow-v1:c:5m', lifecycle: { status: 'tentative', hits: 2, n: 3, base: 0.4 } }];
  const hypotheses = [{ id: 'h1', statement: 'RSI under 30 bounces within a day', status: 'supported' }, { id: 'h2', statement: 'Funding over 50% reverts', status: 'not_supported' }];
  const w = world(t, { clock, triggers, hypotheses });
  await w.episodes.record({ threadId: 'x', question: 'SOL flow?', calls: [{ name: 'flow_state', args: { symbol: 'SOL' } }], outcome: 'answered', answer: 'ok', handles: ['ev_2222222222222222'],
    modelCall: async () => ({ content: '{"happened":"SOL showed net buying in a falling market.","why":"Absorption by sellers.","next":"Check the value area again after the next close."}' }) });
  const out = await w.dreaming.dream({ improve: false });
  const byKey = Object.fromEntries(w.deskState.entries().map(e => [e.key, e]));
  assert.deepEqual([byKey['trigger:flow-v1:a:5m'].kind, byKey['trigger:flow-v1:a:5m'].status], ['rule', 'confirmed']);
  assert.deepEqual([byKey['trigger:flow-v1:b:5m'].kind, byKey['trigger:flow-v1:b:5m'].status], ['trap', 'confirmed']);
  assert.equal(byKey['trigger:flow-v1:c:5m'], undefined, 'a tentative trigger is not memory yet');
  assert.deepEqual([byKey['hypothesis:h1'].kind, byKey['hypothesis:h2'].kind], ['rule', 'trap']);
  assert.deepEqual([byKey['plan:SOL'].status, byKey['plan:SOL'].evidence], ['unconfirmed', ['ev_2222222222222222']]);
  assert.equal(out.derived.length, 5);
  triggers[0].lifecycle.status = 'tentative';
  clock.ms += 15 * 86400_000;
  const later = await w.dreaming.dream({ improve: false });
  assert.ok(later.demoted.includes('trigger:flow-v1:a:5m'), 'a rule whose graded ground fell away is demoted');
  assert.ok(later.demoted.includes('plan:SOL'), 'a plan unconfirmed for 14 days is demoted');
  assert.deepEqual(w.deskState.archive().find(a => a.key === 'plan:SOL').why, 'not confirmed in 14 days');
  assert.equal(readFileSync(join(w.home, 'dreams.jsonl'), 'utf8').trim().split('\n').length, 2, 'every pass is logged');
});

test('improve runs only under the acknowledged critic', async t => {
  const clock = { ms: T0 * 1000 };
  let cycles = 0;
  const loop = { cycle: async () => { cycles++; return { artifacts: 0, results: [] }; } };
  const blocked = world(t, { clock, loop, critic: { check: () => ({ ok: false, reason: 'not acknowledged' }) } });
  assert.deepEqual((await blocked.dreaming.dream()).improve, { skipped: 'not acknowledged' });
  const open = world(t, { clock, loop, critic: { check: () => ({ ok: true }) } });
  assert.deepEqual((await open.dreaming.dream()).improve, { artifacts: 0, results: [] });
  assert.equal(cycles, 1);
});

test('revise: when reflections keep failing validation, a new instruction is proposed and promoted only if it wins the replay', async t => {
  const clock = { ms: T0 * 1000 };
  const modelCall = async ({ messages }) => {
    const system = messages[0].content;
    if (system.startsWith('You revise the instruction')) return { content: JSON.stringify({ text: `${REFLECTION_PROMPT} Spell numbers out as words; better, leave them out.`, rationale: 'figures kept slipping in' }) };
    return { content: system.includes('Spell numbers out') ? '{"happened":"Funding read high on the main venues.","why":"Crowded longs.","next":"Check open interest."}' : '{"happened":"Funding read 12.5% a year.","why":"x","next":"y"}' };
  };
  const w = world(t, { clock, modelCall });
  for (let i = 0; i < 24; i++) await w.episodes.record({ threadId: `t${i}`, question: `BTC funding ${i}?`, calls: [{ name: 'get_funding', args: { symbol: 'BTC' } }], outcome: 'answered', answer: 'Funding is high.', handles: [`ev_${String(i).padStart(16, '0')}`], modelCall });
  assert.ok(w.episodes.recent(5).every(e => e.reflection_error), 'the figures rule rejected every reflection');
  const out = await w.dreaming.dream({ improve: false });
  assert.equal(out.reflection.rate, 1);
  assert.deepEqual([out.prompt.decision, out.prompt.candidate, out.prompt.incumbent], ['promoted', 10, 0]);
  assert.match(w.policy.active().prompts.reflection.text, /Spell numbers out/);
  await w.episodes.record({ threadId: 'n', question: 'ETH funding?', calls: [{ name: 'get_funding', args: { symbol: 'ETH' } }], outcome: 'answered', answer: 'ok', handles: ['ev_9999999999999999'], modelCall });
  assert.equal(w.episodes.forEntity('ETH')[0].reflected_by, 'model', 'the next turn reflects under the promoted instruction');
  assert.throws(() => w.policy.propose({ artifact: 'prompt:reflection', changes: { text: 'Write a reflection as you like, in prose, about the turn. '.repeat(3) } }), /keeps its hard rules/);
});

test('memory guidance is light for strong models and explicit for weaker fallback models', () => {
  assert.ok(memoryGuidance('codex').length < 150);
  assert.match(memoryGuidance('ollama'), /Do not note prices, books or balances[\s\S]*confirmed only after it was graded/);
  assert.equal(memoryGuidance('openai'), memoryGuidance('ollama'));
});

test('revise is bounded: healthy reflections propose nothing, and a candidate that does not win the replay is rejected', async t => {
  const clock = { ms: T0 * 1000 };
  const good = async () => ({ content: '{"happened":"Funding read high on the main venues.","why":"Crowded longs.","next":"Check open interest."}' });
  const healthy = world(t, { clock, modelCall: good });
  for (let i = 0; i < 24; i++) await healthy.episodes.record({ threadId: `t${i}`, question: `BTC ${i}?`, calls: [{ name: 'get_funding', args: { symbol: 'BTC' } }], outcome: 'answered', answer: 'ok', handles: [`ev_${String(i).padStart(16, '0')}`], modelCall: good });
  const h = await healthy.dreaming.dream({ improve: false });
  assert.deepEqual([h.reflection.rate, h.prompt], [0, null], 'nothing to revise');
  const bad = async ({ messages }) => (messages[0].content.startsWith('You revise the instruction') ? { content: JSON.stringify({ text: `${REFLECTION_PROMPT} Please be careful.`, rationale: 'r' }) } : { content: '{"happened":"Funding read 12.5% a year.","why":"x","next":"y"}' });
  const stuck = world(t, { clock, modelCall: bad });
  for (let i = 0; i < 24; i++) await stuck.episodes.record({ threadId: `t${i}`, question: `BTC ${i}?`, calls: [{ name: 'get_funding', args: { symbol: 'BTC' } }], outcome: 'answered', answer: 'ok', handles: [`ev_${String(i).padStart(16, '0')}`], modelCall: bad });
  const s = await stuck.dreaming.dream({ improve: false });
  assert.deepEqual([s.prompt.decision, s.prompt.candidate, s.prompt.incumbent], ['rejected', 0, 0], 'a candidate that does no better is not promoted');
  assert.equal(stuck.policy.active().prompts.reflection, undefined);
});

test('a desk state saved with counts by an earlier version drops them on the next write', t => {
  const home = temp(t);
  writeFileSync(join(home, 'desk-state.json'), JSON.stringify({ updated_at: T0, recent: [], assets: {}, counts: { active_watches: 9 } }));
  const s = createDeskState({ home, now: () => T0 * 1000 });
  s.update({ question: 'q', outcome: 'answered' });
  assert.equal(JSON.parse(readFileSync(join(home, 'desk-state.json'), 'utf8')).counts, undefined);
});

test('a stance a recent handoff carried becomes an unconfirmed entry with the handles it cites; one without evidence does not', async t => {
  const clock = { ms: T0 * 1000 };
  const w = world(t, { clock, stances: [{ statement: 'Hyperliquid funding sits above Binance', evidence_ids: ['ev_0123456789abcdef'], packet: 'pk-1' }, { statement: 'A hunch with nothing behind it', evidence_ids: [], packet: 'pk-1' }] });
  const out = await w.dreaming.dream({ improve: false });
  const stances = w.deskState.entries().filter(e => e.kind === 'stance');
  assert.deepEqual(stances.map(e => [e.text, e.status, e.evidence]), [['Hyperliquid funding sits above Binance', 'unconfirmed', ['ev_0123456789abcdef']]]);
  assert.equal(out.derived.filter(k => k.startsWith('stance:')).length, 1);
});
