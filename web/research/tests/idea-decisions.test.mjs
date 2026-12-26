// A saved idea is a decision (owner, 2026-11-09): selection, size class and horizon, graded once on the price at its
// review date, with the desk state it was saved under. Tested through the idea desk's public tools with fake prices.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createIdeaDesk } from '../core/idea-desk.mjs';

const T0 = Date.UTC(2026, 10, 9, 12) / 1000, H = 3600;
const evidence = [{ tool: 'get_series', evidence_id: 'ev_0000000000000001' }];
const card = (extra = {}) => ({ title: 'BTC up into the week', thesis: 'Spot demand has led the last three weekly opens.', evidence, selection: 'long BTC spot', size_class: 'small', horizon_hours: 24, asset: 'BTC-USD', direction: 'up', ...extra });

function desk(t, { live = () => 100, history = () => null } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'ideas-')), clock = { t: T0 };
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const ideas = createIdeaDesk({ home, now: () => clock.t * 1000, research: { list: () => ({ hypotheses: [] }), grade: async () => null }, scanners: {},
    price: async () => live(clock.t), priceAt: async (_ref, at) => history(at) });
  t.after(() => ideas.close());
  return { ideas, home, clock, tool: n => ideas.tools().find(x => x.name === n).handler };
}

test('a saved idea must be a decision: selection, size class and horizon; it keeps its entry and the desk state it was saved under', async t => {
  const { ideas, home, tool } = desk(t);
  assert.deepEqual(ideas.tools().find(x => x.name === 'idea_card').inputSchema.required, ['title', 'thesis', 'selection', 'size_class', 'horizon_hours']);
  await assert.rejects(tool('idea_card')(card({ size_class: undefined })), /a saved idea is a decision/);
  await assert.rejects(tool('idea_card')(card({ horizon_hours: 0 })), /a saved idea is a decision/);
  await assert.rejects(tool('idea_card')(card({ direction: undefined })), /to be priced/);
  writeFileSync(join(home, 'desk-state.json'), JSON.stringify({ updated_at: T0 - 60, entries: [{ key: 'btc-weekly', kind: 'rule', status: 'confirmed', text: 'BTC weekly opens led by spot', evidence: ['ev_0000000000000001'] }], recent: [{ at: T0 - 60, trace_id: 'tr_1', question: 'BTC into the week?', handles: ['ev_0000000000000001'] }] }));
  const { idea } = await tool('idea_card')(card());
  assert.deepEqual(idea.decision, { selection: 'long BTC spot', size_class: 'small', horizon_hours: 24, review_at: T0 + 24 * H, cost_bps: 10, asset: 'BTC-USD', series_kind: 'crypto', direction: 'up' });
  assert.deepEqual([idea.tracking.entry, idea.tracking.entry_at], [100, T0], 'priced when saved');
  assert.deepEqual([idea.desk_state.taken_at, idea.desk_state.entries.map(e => e.key), idea.desk_state.recent[0].trace_id], [T0, ['btc-weekly'], 'tr_1']);
  await assert.rejects(tool('track_idea')({ id: idea.id, asset: 'BTC-USD' }), /took its entry when saved/);
});

test('graded at the review date, not later: the right direction over the wrong horizon is a miss', async t => {
  // The price is flat to the review date and rallies after it: a direction-only read a day later would call it right.
  const prices = { [T0]: 100, [T0 + 24 * H]: 99.8 };
  const { clock, tool } = desk(t, { live: () => 120, history: at => prices[at] ?? null });
  const { idea } = await tool('idea_card')(card());
  assert.equal((await tool('decay_check')({ id: idea.id })).checks.find(c => c.check === 'decision').status, 'pending');
  clock.t = T0 + 48 * H;
  const listed = (await tool('list_ideas')({})).ideas[0];
  assert.deepEqual([listed.grade.status, listed.grade.exit, listed.grade.price_source], ['miss', 99.8, 'history']);
  assert.deepEqual([listed.confidence.source, listed.confidence.n, listed.confidence.hits], ['decision', 1, 0]);
  assert.equal((await tool('decay_check')({ id: idea.id })).verdict, 'miss at review');
});

test('without history a live price counts only within a quarter of the horizon, and the grade is kept once made', async t => {
  let live = 100;
  const { clock, tool } = desk(t, { live: () => live });
  const early = (await tool('idea_card')(card())).idea, late = (await tool('idea_card')(card({ title: 'ETH up into the week', selection: 'long ETH spot', asset: 'ETH-USD', size_class: 'large' }))).idea;
  live = 103;
  clock.t = T0 + 29 * H;
  const graded = await tool('decay_check')({ id: early.id });
  assert.deepEqual([graded.checks.find(c => c.check === 'decision').status, graded.checks.find(c => c.check === 'decision').price_source], ['hit', 'live'], '5 h after a 24 h horizon is within tolerance');
  live = 80;
  clock.t = T0 + 31 * H;
  assert.equal((await tool('decay_check')({ id: early.id })).checks.find(c => c.check === 'decision').status, 'hit', 'a later price never regrades it');
  assert.equal((await tool('decay_check')({ id: late.id })).verdict, 'missed at review', '7 h after is beyond tolerance');
  const sizes = (await tool('list_ideas')({ status: 'all' })).by_size_class;
  assert.deepEqual([sizes.small, sizes.large], [{ graded: 1, hits: 1, hit_rate: 1 }, { graded: 0, hits: 0, hit_rate: null }], 'missed grades are not counted');
});

test('a decision with no asset is graded by hand', async t => {
  const { clock, tool } = desk(t);
  const { idea } = await tool('idea_card')(card({ asset: undefined, direction: undefined, selection: 'short the Kalshi side of the rate-cut gap' }));
  assert.equal(idea.tracking, null);
  clock.t = T0 + 25 * H;
  assert.equal((await tool('decay_check')({ id: idea.id })).verdict, 'ungradeable at review');
});

test('confidence uses the grade just stored, even when a second price would reverse it', async t => {
  let calls = 0;
  const { clock, tool } = desk(t, { live: at => at === T0 ? 100 : ++calls === 1 ? 110 : 90 });
  await tool('idea_card')(card());
  clock.t += 24 * H;
  const [listed] = (await tool('list_ideas')({})).ideas;
  assert.deepEqual([listed.grade.status, listed.confidence.hits], ['hit', 1]);
  const [saved] = (await tool('list_ideas')({})).ideas;
  assert.deepEqual(saved.grade, listed.grade);
  assert.equal(calls, 1);
});

test('a transient failure is retried, then decay reads history just once for a completed grade', async t => {
  let available = false, historyReads = 0;
  const { clock, tool } = desk(t, {
    live: at => at === T0 ? 100 : null,
    history: at => { historyReads++; return available ? (at === T0 ? 100 : 110) : null; },
  });
  const { idea } = await tool('idea_card')(card());
  clock.t += 24 * H;
  assert.equal((await tool('list_ideas')({})).ideas[0].grade.status, 'waiting');
  available = true;
  historyReads = 0;
  const check = await tool('decay_check')({ id: idea.id });
  assert.equal(check.confidence.hits, 1);
  assert.equal(historyReads, 2);
});
