import assert from 'node:assert/strict';
import { openHarnessStore } from '../harness-store.mjs';
import { createCouncil } from '../harness-council.mjs';
import { createPostmortems, POSTMORTEMS_SCHEMA } from '../council-postmortem.mjs';

const T0 = 1_800_000_000;
const DECIDED = T0 + 10, CLOSED = T0 + 7200;
const facts = { quote_fresh: true, pool_health: 'ok', edge_bps: 30, signal_status: 'forward-testing', evidence: [] };

/** One accepted NVDA call held for two hours, quotes every 30 minutes, plus observations outside the window. */
function desk() {
  const store = openHarnessStore(':memory:');
  const q = (key, t, mid, fetched = t + 1) => ({ source: 'rh', kind: 'quote', key, observed_at: t, fetched_at: fetched, max_age_s: 120, value: { mid } });
  const held = store.record([q('NVDA', DECIDED, 100), q('NVDA', T0 + 1800, 96), q('NVDA', T0 + 3600, 103), q('NVDA', CLOSED, 98)]);
  const [early] = store.record([q('NVDA', T0 - 20_000, 90)]);
  const [amd] = store.record([q('AMD', T0 + 1800, 50)]);
  const [late] = store.record([q('NVDA', CLOSED + 100, 97, CLOSED + 99_999)]);
  const council = createCouncil(store, { eligibility: { jurisdiction: 'CA', status: 'confirmed' } });
  const call = council.propose({ at: T0, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', thesis: 'trend', falsifier: 'quote 3% under entry', facts });
  council.accept(call.id, { pre_mortem: 'loses if it gaps down', acked: call.checklist.map(i => i.id), entry_price: 100, at: DECIDED });
  council.close(call.id, { exit_price: 98, at: CLOSED });
  return { store, council, pm: createPostmortems(store, council), call: council.get(call.id), ids: { held, early, amd, late } };
}
const draft = (call, over = {}) => ({ call_id: call.id, summary: 'Bought on trend, closed 2% lower.', what_happened: 'Dipped 4%, recovered, then faded.',
  pre_mortem_check: 'did_not', lesson: 'Wait for the first hour after a gap.', suggested_tags: [], ...over });
const run = (drafts, over = {}) => ({ schema: POSTMORTEMS_SCHEMA, agent: 'postmortem', run_id: 'pm-2027-01-15', drafts, ...over });

// Context: the call as decided, its outcome, excursions from the store, and only observations in the call's window.
{
  const { pm, call, ids } = desk();
  assert.deepEqual(pm.pending(), [call.id]);
  const ctx = pm.context(call.id, CLOSED + 10);
  assert.equal(ctx.call.realized_pct, -2);
  assert.equal(ctx.call.pre_mortem, 'loses if it gaps down');
  assert.equal(ctx.excursions.worst_pct, -4, 'the 96 dip against a 100 entry');
  assert.equal(ctx.excursions.best_pct, 3);
  const seen = ctx.observations.map(o => o.id);
  for (const id of ids.held) assert.ok(seen.includes(id), `held observation ${id} is in context`);
  assert.ok(!seen.includes(ids.early), 'observations before the window are left out');
  assert.ok(!seen.includes(ids.amd), 'other symbols are left out');
  assert.ok(!seen.includes(ids.late), 'observations not yet known are left out');
}

// A draft is stored as a draft: nothing is tagged until the owner confirms.
{
  const { pm, council, call, ids } = desk();
  const out = pm.ingest(run([draft(call, { suggested_tags: [{ tag: 'chased_move', why: 'Bought after a 3% run.', evidence: [ids.held[0]] }] })]), { at: CLOSED + 60 });
  assert.equal(out.recorded.length, 1, JSON.stringify(out.rejected));
  assert.deepEqual(out.recorded[0].suggested, ['chased_move']);
  assert.deepEqual(council.get(call.id).tags, [], 'the agent never tags');
  const next = council.propose({ at: CLOSED + 100, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', facts });
  assert.ok(!next.checklist.some(i => i.id === 'repeat:chased_move'), 'an unconfirmed suggestion does not reach the checklist');
  assert.deepEqual(pm.pending(), [], 'a drafted call leaves the queue');
}

// Refused outright: tagging, restating the outcome, confirming, unknown fields, open calls, missing text.
{
  const { pm, council, call, ids } = desk();
  const open = council.propose({ at: T0, symbol: 'AMD', signal: 'x', side: 'buy', facts });
  const cases = [
    [draft(call, { tags: ['chased_move'] }), /tags refused: agents suggest tags; only the owner applies them/],
    [draft(call, { realized_pct: 5 }), /realized_pct refused: the outcome comes from the journal/],
    [draft(call, { confirmed: true }), /confirmed refused: only the owner confirms/],
    [draft(call, { blame: 'owner' }), /unknown field blame/],
    [draft(call, { pre_mortem_check: 'maybe' }), /pre_mortem_check must be one of/],
    [draft(call, { lesson: '' }), /lesson is required/],
    [draft(open), /is not an accepted, closed call/],
  ];
  const out = pm.ingest(run(cases.map(([d]) => d)), { at: CLOSED + 60 });
  assert.equal(out.recorded.length, 0);
  for (const [i, [, reason]] of cases.entries()) assert.match(out.rejected[i].reasons.join(' | '), reason, `case ${i}`);
  void ids;
}

// Tag evidence must be real, known, about the symbol and inside the call's window; bad suggestions are dropped.
{
  const { pm, call, ids } = desk();
  const out = pm.ingest(run([draft(call, { suggested_tags: [
    { tag: 'chased_move', why: 'ran before entry', evidence: [ids.early] },
    { tag: 'thin_evidence', why: 'AMD said so', evidence: [ids.amd] },
    { tag: 'weekend_gap', why: 'later print', evidence: [ids.late] },
    { tag: 'fee_unknown', why: 'made up', evidence: [424242] },
    { tag: 'vibes', why: 'no', evidence: [ids.held[0]] },
    { tag: 'ignored_falsifier', why: '', evidence: [ids.held[1]] },
  ] })]), { at: CLOSED + 60 });
  const dropped = out.recorded[0].dropped.join(' | ');
  assert.match(dropped, new RegExp(`observation ${ids.early} is outside the call's window`));
  assert.match(dropped, new RegExp(`observation ${ids.amd} is about AMD, not NVDA`));
  assert.match(dropped, new RegExp(`observation ${ids.late} was not known yet`));
  assert.match(dropped, /observation 424242 does not exist/);
  assert.match(dropped, /only the first 5 suggested tags are read/);
  assert.deepEqual(out.recorded[0].suggested, [], 'every suggestion in the first five had a problem');
}

// The owner confirms some suggestions, which become tags and checklist items; unsuggested tags cannot be smuggled in.
{
  const { pm, council, call, ids } = desk();
  const { recorded: [d] } = pm.ingest(run([draft(call, { suggested_tags: [
    { tag: 'chased_move', why: 'Bought after a 3% run.', evidence: [ids.held[0]] },
    { tag: 'ignored_falsifier', why: 'Held through the 4% dip.', evidence: [ids.held[1]] },
  ] })]), { at: CLOSED + 60 });
  assert.throws(() => pm.confirm(d.id, { tags: ['eligibility'], at: CLOSED + 70 }), /not suggested in this draft: eligibility/);
  const done = pm.confirm(d.id, { tags: ['ignored_falsifier'], note: '', at: CLOSED + 80 });
  assert.equal(done.status, 'confirmed');
  assert.deepEqual(done.confirmed_tags, ['ignored_falsifier']);
  const tagged = council.get(call.id);
  assert.deepEqual(tagged.tags, ['ignored_falsifier'], 'only the confirmed tag is applied');
  assert.match(tagged.tag_rows[0].note, new RegExp(`Held through the 4% dip\\. \\(confirmed by the owner from draft ${d.id}\\)`));
  const next = council.propose({ at: CLOSED + 100, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', facts });
  assert.ok(next.checklist.some(i => i.id === 'repeat:ignored_falsifier'), 'a confirmed tag reaches the next checklist');
  assert.throws(() => pm.confirm(d.id, { tags: [], at: CLOSED + 90 }), /already confirmed/);
}

// Dismissing applies nothing, and a call gets one post-mortem: a retry or a later run is skipped.
{
  const { pm, council, call, ids } = desk();
  const payload = run([draft(call, { suggested_tags: [{ tag: 'chased_move', why: 'ran', evidence: [ids.held[0]] }] })]);
  const { recorded: [d] } = pm.ingest(payload, { at: CLOSED + 60 });
  assert.equal(pm.ingest(payload, { at: CLOSED + 61 }).skipped[0].reason, 'this call already has a post-mortem draft');
  assert.equal(pm.dismiss(d.id, { at: CLOSED + 70, reason: 'disagree' }).status, 'dismissed');
  assert.deepEqual(council.get(call.id).tags, []);
  assert.deepEqual(pm.pending(), [], 'a dismissed draft is not redrafted');
  assert.equal(pm.ingest(run([draft(call)], { run_id: 'pm-next-day' }), { at: CLOSED + 99 }).skipped.length, 1);
}

// Malformed runs are refused whole.
{
  const { pm } = desk();
  assert.throws(() => pm.ingest(run([], { schema: 'x' }), { at: CLOSED }), /schema council-postmortems\/v1/);
  assert.throws(() => pm.ingest(run([], { agent: 'Bad Agent' }), { at: CLOSED }), /short lower-case name/);
  assert.throws(() => pm.ingest(run(Array(21).fill({})), { at: CLOSED }), /at most 20 drafts/);
}
console.log('council post-mortem tests passed');
