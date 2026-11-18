// Threshold handoffs: past the threshold a conversation becomes a packet of open questions, stances citing this
// conversation's evidence handles, receipts, watches, hypotheses and pins; the continuation starts from it; the same
// packet shape runs a study in the background on data given by handle.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { crossesThreshold, checkAuthored, createHandoffs, renderPacket } from '../core/handoff.mjs';
import { createEvidenceStore } from '../core/evidence-store.mjs';
import { createJobRunner } from '../core/job-runner.mjs';
import { labelStats, ruleSearch, backtest, regimes } from '../series/series-compute.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

function setup(t) {
  const home = mkdtempSync(join(tmpdir(), 'handoff-')), evidence = createEvidenceStore({ home }), jobs = createJobRunner({ home });
  const desk = { jobs, compute: { labelStats, ruleSearch, backtest, regimes }, watches: { listWatches: () => ({ watches: [{ id: 'w1', name: 'ETH > 3000', kind: 'price', condition: { op: '>', value: 3000 }, last_value: 2236 }] }) },
    research: { list: () => ({ hypotheses: [{ id: 'h1', statement: 'BTC rises after RSI under 30' }] }) }, memory: { listPins: () => ({ pins: [{ id: 'p1', title: 'Funding baseline' }] }) } };
  const handoffs = createHandoffs({ home, evidence, desk });
  t.after(() => { handoffs.close(); jobs.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  return { evidence, handoffs, jobs };
}

test('the threshold is a share of the context window, or a token count when the window is unknown', () => {
  assert.equal(crossesThreshold({ input_tokens: 130000, context_window: 200000 }), true);
  assert.equal(crossesThreshold({ input_tokens: 110000, context_window: 200000 }), false);
  assert.equal(crossesThreshold({ input_tokens: 160000 }), true);
  assert.equal(crossesThreshold({ input_tokens: 20000 }, { tokens: 10000 }), true);
  assert.equal(crossesThreshold(null), false);
});

test('a stance must cite a handle from this conversation; questions are short and capped', () => {
  const a = checkAuthored({ open_questions: Array.from({ length: 12 }, (_, i) => `Q${i}\n  more`), stances: [{ statement: 'Funding is rich', evidence_ids: ['ev_aaaaaaaaaaaaaaaa', 'ev_ffffffffffffffff'] }, { statement: 'Made up', evidence_ids: ['ev_ffffffffffffffff'] }, { statement: 'No citation' }] }, ['ev_aaaaaaaaaaaaaaaa']);
  assert.equal(a.open_questions.length, 8);
  assert.equal(a.open_questions[0], 'Q0 more');
  assert.deepEqual(a.stances, [{ statement: 'Funding is rich', evidence_ids: ['ev_aaaaaaaaaaaaaaaa'] }]);
});

test('the packet carries handles, not prose, and the continuation starts from it', async t => {
  const { evidence, handoffs } = setup(t);
  const fund = evidence.put({ tool: 'get_funding', args: { symbol: 'BTC' }, payload: { kind: 'perp_funding' }, threadId: 'T1' });
  evidence.put({ tool: 'get_series', args: { asset: 'ETH' }, payload: { kind: 'other' }, threadId: 'OTHER' });
  let prompt;
  const packet = await handoffs.write({ threadId: 'T1', transcript: [{ role: 'user', content: 'Is BTC funding rich?' }, { role: 'assistant', content: 'Yes, versus Binance.' }],
    modelCall: async input => { prompt = input.messages[1].content; return { content: JSON.stringify({ open_questions: ['Does the gap persist?'], stances: [{ statement: 'Hyperliquid funding sits above Binance', evidence_ids: [fund, 'ev_0000000000000000'] }] }) }; } });
  assert.match(prompt, new RegExp(fund));
  assert.doesNotMatch(prompt, /ETH/, 'only this conversation\'s receipts');
  assert.deepEqual(packet.receipts.map(r => r.id), [fund]);
  assert.deepEqual(packet.stances, [{ statement: 'Hyperliquid funding sits above Binance', evidence_ids: [fund] }]);
  assert.deepEqual([packet.watches[0].id, packet.hypotheses[0].id, packet.pins[0].id], ['w1', 'h1', 'p1']);
  assert.deepEqual(handoffs.forThread(packet.to_thread).id, packet.id);
  assert.equal(handoffs.forThread('T1'), null, 'the old conversation is not a continuation');
  const text = renderPacket(packet);
  assert.match(text, /Open questions:\n- Does the gap persist\?/);
  assert.match(text, new RegExp(`Hyperliquid funding sits above Binance \\[${fund}\\]`));
  let seen, step = 0;
  await runAgentTurn({ question: 'Where were we?', handoff: packet, tools: [], toolMap: false, emit: () => {}, modelCall: async ({ messages }) => { seen ??= messages; step++; return { content: 'We were on the funding gap.' }; } });
  assert.ok(seen.some(m => m.role === 'system' && m.content.startsWith(`Handoff packet ${packet.id}`)));
  const failed = await handoffs.write({ threadId: 'T1', modelCall: async () => { throw new Error('quota'); } });
  assert.deepEqual([failed.author_error, failed.receipts.length], ['quota', 1], 'a failed author still hands off the receipts');
});

test('a packet job runs a study on data given by handle and returns a sub-run kept as a handle', async t => {
  const { evidence, handoffs, jobs } = setup(t);
  const rows = Array.from({ length: 300 }, (_, i) => ({ time: i * 86400, close: 100 + Math.sin(i / 5) * 10 + i * 0.1 }));
  const input = evidence.put({ tool: 'get_series', args: { asset: 'BTC' }, payload: { kind: 'price_series', symbol: 'BTC-USD', rows }, threadId: 'T1' });
  const tool = handoffs.tools({ threadId: 'T1' }).find(x => x.name === 'packet_job');
  const started = tool.handler({ task: 'series_label_stats', evidence_id: input, args: { horizon: 5 } });
  assert.equal(started.packet.inputs[0].id, input);
  const done = await jobs.settled(started.job.id);
  assert.equal(done.status, 'done', done.error);
  const sub = evidence.get(done.result.result_evidence_id);
  assert.equal(sub.payload.kind, 'series_label_stats_subrun');
  assert.equal(sub.payload.input, input);
  assert.equal(sub.payload.all.n, 295);
  assert.throws(() => tool.handler({ task: 'series_label_stats', evidence_id: evidence.put({ tool: 'x', args: {}, payload: { rows: [1] } }) }), /no series of 120\+ rows/);
  assert.throws(() => tool.handler({ task: 'drop_tables', evidence_id: input }), /task must be one of/);
});

test('recentStances: the stances recent handoffs carried, each with the handles it cites; old packets age out', async t => {
  const home = mkdtempSync(join(tmpdir(), 'hs-'));
  let clock = 1_794_000_000_000;
  const evidence = createEvidenceStore({ home, now: () => clock }), handoffs = createHandoffs({ home, evidence, now: () => clock });
  t.after(() => { handoffs.close(); evidence.close(); rmSync(home, { recursive: true, force: true }); });
  const id = evidence.put({ tool: 'get_funding', args: { symbol: 'BTC' }, payload: { kind: 'perp_funding', rate: 0.0001 }, threadId: 'th' });
  await handoffs.write({ threadId: 'th', transcript: [{ role: 'user', content: 'BTC funding?' }], modelCall: async () => ({ content: JSON.stringify({ open_questions: [], stances: [{ statement: 'Funding is rich on Hyperliquid', evidence_ids: [id] }] }) }) });
  assert.deepEqual(handoffs.recentStances().map(s => [s.statement, s.evidence_ids]), [['Funding is rich on Hyperliquid', [id]]]);
  clock += 15 * 86400_000;
  assert.deepEqual(handoffs.recentStances(), [], 'past 14 days a handoff no longer feeds the desk state');
});
