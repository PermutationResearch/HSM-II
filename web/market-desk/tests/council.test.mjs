import assert from 'node:assert/strict';
import { openHarnessStore } from '../harness-store.mjs';
import { createCouncil, debate, verdictFrom, buildFacts, MISTAKE_TAGS, MIN_SAMPLE, STALE_PROPOSAL_S } from '../harness-council.mjs';

const T0 = 1_800_000_000;
const good = { edge_bps: 40, fee_source: 'pool', impact_bps: 10, impact_cap_bps: 60, pool_health: 'ok', quote_fresh: true,
  move_pct_recent: 0.5, signal_status: 'forward-testing', weekend: false, evidence: [1, 2] };
const idea = (over = {}) => ({ at: T0, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', thesis: 'trend', falsifier: 'closes below 200d',
  confidence: 65, facts: good, ...over });
const fresh = (eligibility = 'confirmed', opts = {}) => {
  const store = openHarnessStore(':memory:');
  return { store, council: createCouncil(store, { eligibility: { jurisdiction: 'CA', status: eligibility }, ...opts }) };
};

// Debate is deterministic and each point is traceable to its evidence.
{
  const roles = debate({ ...good, eligibility: 'confirmed' });
  assert.ok(roles.bull.some(p => p.claim.includes('edge 40.0 bps') && p.evidence.length === 2), 'bull point cites its observation ids');
  assert.equal(roles.risk.filter(r => r.veto).length, 0, 'healthy facts raise no veto');
}

// Any veto blocks; a tied debate waits; a bear-heavy debate does not propose.
{
  assert.equal(verdictFrom({ bull: [{}], bear: [], risk: [{ veto: true }] }), 'no_trade', 'a veto blocks even with a strong bull case');
  assert.equal(verdictFrom({ bull: [{}], bear: [{}], risk: [] }), 'watch', 'tied debate waits');
  assert.equal(verdictFrom({ bull: [{}], bear: [{}, {}], risk: [] }), 'no_trade', 'bear outweighs bull');
  assert.equal(verdictFrom({ bull: [{}, {}], bear: [], risk: [] }), 'propose');
}

// Sizing is never the proposer's: an idea carrying its own size is refused before anything is recorded.
{
  const { council, store } = fresh('confirmed');
  for (const field of ['size_pct', 'target_pct', 'usd', 'qty'])
    assert.throws(() => council.propose(idea({ [field]: 5 })), new RegExp(`${field} is not accepted`));
  assert.equal(council.history().length, 0, 'a refused proposal writes no call');
  assert.equal(store.decisions(0).length, 0, 'and no desk receipt');
}

// Unconfirmed eligibility is a veto: nothing is actionable until the jurisdiction is confirmed.
{
  const { council } = fresh('unknown');
  const c = council.propose(idea());
  assert.equal(c.verdict, 'no_trade', 'unknown eligibility blocks a clean proposal');
  assert.ok(debate({ ...good, eligibility: 'unknown' }).risk.some(r => /eligibility/.test(r.claim)));
}

// Confirmed eligibility plus clean facts gives a proposal, recorded with a digest and the desk receipt.
{
  const { council, store } = fresh('confirmed');
  const c = council.propose(idea());
  assert.equal(c.verdict, 'propose');
  assert.match(c.digest, /^[0-9a-f]{64}$/);
  assert.ok(store.decisions(0).some(d => d.signal === 'council:momentum_6_1' && d.detail.call_id === c.id), 'desk receipt links to the call');
}

// Accepting needs a pre-mortem and every checklist item acknowledged, and records a decision only.
{
  const { council } = fresh('confirmed');
  const c = council.propose(idea());
  const ids = c.checklist.map(i => i.id);
  assert.throws(() => council.accept(c.id, { pre_mortem: '', acked: ids, entry_price: 10, at: T0 + 1 }), /pre-mortem is required/);
  assert.throws(() => council.accept(c.id, { pre_mortem: 'stop', acked: ids.slice(1), entry_price: 10, at: T0 + 1 }), /checklist not acknowledged: pre_mortem|checklist not acknowledged: eligibility/);
  assert.throws(() => council.accept(c.id, { pre_mortem: 'stop', acked: ids, entry_price: 0, at: T0 + 1 }), /positive number/);
  const accepted = council.accept(c.id, { pre_mortem: 'A 10% gap down on earnings', acked: ids, entry_price: 10, at: T0 + 1 });
  assert.equal(accepted.owner_action, 'accepted');
  assert.throws(() => council.reject(c.id, { at: T0 + 2 }), /already accepted/, 'a decision cannot be overwritten');
}

// Remembered mistakes: a tag on NVDA shows up as a checklist item the owner must acknowledge on the next NVDA call.
{
  const { council } = fresh('confirmed');
  const first = council.propose(idea({ at: T0 }));
  council.accept(first.id, { pre_mortem: 'x', acked: first.checklist.map(i => i.id), entry_price: 10, at: T0 + 1 });
  council.tag(first.id, 'chased_move', { note: 'bought after a 4% day', at: T0 + 2 });
  const second = council.propose(idea({ at: T0 + 100 }));
  const repeat = second.checklist.find(i => i.id === 'repeat:chased_move');
  assert.ok(repeat, 'a past mistake on the same symbol becomes a checklist item');
  assert.equal(repeat.times, 1);
  const ackedWithoutRepeat = second.checklist.map(i => i.id).filter(id => id !== 'repeat:chased_move');
  assert.throws(() => council.accept(second.id, { pre_mortem: 'x', acked: ackedWithoutRepeat, entry_price: 10, at: T0 + 101 }),
    /repeat:chased_move/, 'the owner cannot accept without acknowledging the repeated mistake');
  assert.deepEqual(council.repeatWarnings(idea({ symbol: 'NVDA' })), [{ tag: 'chased_move', times: 1, meaning: MISTAKE_TAGS.chased_move }]);
  assert.deepEqual(council.repeatWarnings(idea({ symbol: 'AAPL', signal: 'other_rule' })), [], 'unrelated symbol and rule get no warning');
}

// Tagging validation: unknown tags refused, "other" needs a note.
{
  const { council } = fresh('confirmed');
  const c = council.propose(idea());
  assert.throws(() => council.tag(c.id, 'vibes', { at: T0 }), /unknown tag/);
  assert.throws(() => council.tag(c.id, 'other', { note: '  ', at: T0 }), /needs a note/);
  assert.equal(council.tag(c.id, 'other', { note: 'news spike', at: T0 }).length, 1);
}

// Closing: realized return is signed for the side, and only accepted calls close.
{
  const { council } = fresh('confirmed');
  const buy = council.propose(idea());
  assert.throws(() => council.close(buy.id, { exit_price: 11, at: T0 + 5 }), /was not accepted/);
  council.accept(buy.id, { pre_mortem: 'x', acked: buy.checklist.map(i => i.id), entry_price: 10, at: T0 + 1 });
  assert.equal(council.close(buy.id, { exit_price: 11, at: T0 + 5 }).realized_pct, 10);
  const sell = council.propose(idea({ side: 'sell', at: T0 + 200, symbol: 'TSLA' }));
  council.accept(sell.id, { pre_mortem: 'x', acked: sell.checklist.map(i => i.id), entry_price: 10, at: T0 + 201 });
  assert.equal(Math.round(council.close(sell.id, { exit_price: 9, at: T0 + 205 }).realized_pct), 10, 'a short that falls 10% gains 10%');
}

// Scorecard: followed vs overridden, expiry marks ignored proposals, and small samples are flagged.
{
  const { council } = fresh('confirmed');
  const a = council.propose(idea({ at: T0 }));
  council.accept(a.id, { pre_mortem: 'x', acked: a.checklist.map(i => i.id), entry_price: 10, at: T0 + 1 });
  council.close(a.id, { exit_price: 12, at: T0 + 2 });
  const b = council.propose(idea({ at: T0 + 10, symbol: 'AMD' }));
  assert.equal(council.expire(T0 + 10 + STALE_PROPOSAL_S + 1), 1, 'stale unanswered proposal is marked ignored');
  assert.equal(council.get(b.id).owner_action, 'ignored');
  const card = council.scorecard();
  assert.equal(card.sample.closed, 1);
  assert.equal(card.followed_desk.n, 1);
  assert.equal(card.followed_desk.hit_rate, 1);
  assert.equal(card.overall.low_sample, true, `below ${MIN_SAMPLE} closed calls is flagged`);
  assert.match(card.note, /not meaningful/);
  assert.ok(card.calibration['60-69'], 'confidence 65 falls in the 60-69 band');
}

// Morning brief: quiet days say so; changes are listed.
{
  const { council } = fresh('confirmed');
  assert.deepEqual(council.brief(T0, T0 + 3600).lines, ['Nothing changed since the last brief.']);
  council.propose(idea({ at: T0 + 100 }));
  const b = council.brief(T0, T0 + 3600);
  assert.equal(b.changed, true);
  assert.ok(b.lines.some(l => l.startsWith('NEW PROPOSE: buy NVDA')));
  assert.ok(b.lines.some(l => l.startsWith('PENDING YOUR DECISION: 1')));
}

// Shared memory: export is portable, import dedupes by digest, and foreign schemas are refused.
{
  const src = fresh('confirmed');
  const c = src.council.propose(idea());
  src.council.accept(c.id, { pre_mortem: 'x', acked: c.checklist.map(i => i.id), entry_price: 10, at: T0 + 1 });
  src.council.tag(c.id, 'thin_evidence', { at: T0 + 2 });
  src.council.close(c.id, { exit_price: 9, at: T0 + 3 });
  const snap = JSON.parse(JSON.stringify(src.council.exportJournal('desk-a')));
  const dst = fresh('confirmed');
  assert.deepEqual(dst.council.importJournal(snap), { added: 1, skipped: 0 });
  assert.deepEqual(dst.council.importJournal(snap), { added: 0, skipped: 1 }, 'second import is a no-op');
  const imported = dst.council.history()[0];
  assert.equal(imported.realized_pct, -10);
  assert.deepEqual(imported.tags, ['thin_evidence'], 'post-mortem tags travel with the call');
  assert.throws(() => dst.council.importJournal({ ...snap, schema: 'council/v9' }), /unsupported schema/);
}
// Facts come from the store as of the decision time: a later quote is invisible, and a missing pool is "unknown", not healthy.
{
  const store = openHarnessStore(':memory:');
  const [qa] = store.record([{ source: 's', kind: 'quote', key: 'NVDA', observed_at: T0 - 60, fetched_at: T0 - 59, max_age_s: 120, value: { mid: 100 } }]);
  store.record([{ source: 's', kind: 'quote', key: 'NVDA', observed_at: T0 + 50, fetched_at: T0 + 500, max_age_s: 120, value: { mid: 150 } }]);
  const f = buildFacts(store, 'NVDA', T0, { signalStatus: 'forward-testing', eligibility: 'confirmed' });
  assert.equal(f.quote_fresh, true, 'the quote known at T0 is fresh');
  assert.equal(f.pool_health, 'unknown', 'no pool observation is unknown, not ok');
  assert.deepEqual(f.evidence, [qa], 'evidence lists only the observations the decision could see');
  assert.equal(f.move_pct_recent, null, 'one observation is not a move');
}
console.log('council tests passed');
