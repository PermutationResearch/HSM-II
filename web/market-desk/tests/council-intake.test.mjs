import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { openHarnessStore } from '../harness-store.mjs';
import { createCouncil } from '../harness-council.mjs';
import { ingestProposals, PROPOSALS_SCHEMA, MAX_IDEAS_PER_RUN } from '../council-intake.mjs';
import { runCouncilCli } from '../council-cli.mjs';

// Friday 2027-01-15 03:00 ET: a weekday, so no weekend bear point.
const T0 = 1_800_000_000;

function market({ eligibility = 'confirmed', feeSource = 'pool' } = {}) {
  const store = openHarnessStore(':memory:');
  const [quote, pool, other] = store.record([
    { source: 'rh', kind: 'quote', key: 'NVDA', observed_at: T0 - 30, fetched_at: T0 - 29, max_age_s: 120, value: { mid: 100 } },
    { source: 'chain', kind: 'pool', key: 'NVDA', observed_at: T0 - 20, fetched_at: T0 - 19, max_age_s: 300, value: { mid: 100.1, fee_source: feeSource } },
    { source: 'rh', kind: 'quote', key: 'AMD', observed_at: T0 - 30, fetched_at: T0 - 29, max_age_s: 120, value: { mid: 50 } },
  ]);
  const [late] = store.record([{ source: 'rh', kind: 'quote', key: 'NVDA', observed_at: T0 - 10, fetched_at: T0 + 600, max_age_s: 120, value: { mid: 130 } }]);
  const council = createCouncil(store, { eligibility: { jurisdiction: 'CA', status: eligibility } });
  return { store, council, ids: { quote, pool, other, late } };
}
const idea = (ids, over = {}) => ({ symbol: 'NVDA', side: 'buy', thesis: 'quote and pool agree after a quiet session', falsifier: 'pool trades 1% under the quote',
  confidence: 60, bull: [{ claim: 'pool mid within 10 bps of the quote', evidence: [ids.quote, ids.pool] }], ...over });
const run = (ideas, over = {}) => ({ schema: PROPOSALS_SCHEMA, agent: 'research', run_id: 'r-2027-01-15', ideas, ...over });

// A cited idea becomes a proposed call, tagged with its agent and run, and nobody has decided anything.
{
  const { store, council, ids } = market();
  const out = ingestProposals(store, council, run([idea(ids)]), { at: T0 });
  assert.equal(out.recorded.length, 1, JSON.stringify(out.rejected));
  const call = council.get(out.recorded[0].id);
  assert.equal(call.source, 'agent:research');
  assert.equal(call.run_id, 'r-2027-01-15');
  assert.equal(call.signal, 'agent:research');
  assert.equal(call.owner_action, null, 'an agent run never decides');
  assert.deepEqual(call.roles.agent.bull[0].evidence, [ids.quote, ids.pool]);
  assert.ok(call.evidence.includes(ids.quote) && call.evidence.includes(ids.pool), 'cited ids are the call evidence');
  assert.ok(call.roles.bear.some(b => /no validation evidence/.test(b.claim)), 'agent rules start unvalidated');
}

// Sizing, verdicts, owner decisions and the agent's own facts or numbers are refused before anything is written.
{
  const { store, council, ids } = market();
  const cases = [
    [{ size_pct: 5 }, /size_pct refused: agents do not size/],
    [{ usd: 1000 }, /usd refused/],
    [{ verdict: 'propose' }, /verdict refused: agents do not set verdicts/],
    [{ owner_action: 'accepted' }, /owner_action refused: only the owner decides/],
    [{ facts: { pool_health: 'ok' } }, /facts refused: facts come from the harness store/],
    [{ edge_bps: 90 }, /edge_bps refused: agent numbers are not evidence/],
    [{ signal_status: 'validated' }, /signal_status refused/],
    [{ mood: 'bullish' }, /unknown field mood/],
    [{ falsifier: '' }, /falsifier is required/],
    [{ confidence: 0.7 }, /confidence must be an integer/],
  ];
  const out = ingestProposals(store, council, run(cases.map(([over]) => idea(ids, over))), { at: T0 });
  assert.equal(out.recorded.length, 0);
  for (const [i, [, reason]] of cases.entries()) assert.match(out.rejected[i].reasons.join(' | '), reason, `case ${i}`);
  assert.equal(council.history().length, 0, 'refused ideas write no calls');
  assert.equal(store.decisions(0).length, 0, 'and no receipts');
}

// Evidence must exist, be known at intake time and be about the idea's symbol; anything else is dropped.
{
  const { store, council, ids } = market();
  const bull = [
    { claim: 'quote is fresh', evidence: [ids.quote] },
    { claim: 'trust me', evidence: [] },
    { claim: 'later print', evidence: [ids.late] },
    { claim: 'AMD is strong', evidence: [ids.other] },
    { claim: 'made-up id', evidence: [999_999] },
  ];
  const out = ingestProposals(store, council, run([idea(ids, { bull })]), { at: T0 });
  const dropped = out.recorded[0].dropped_claims.join(' | ');
  assert.match(dropped, /no observation ids cited \("trust me"\)/);
  assert.match(dropped, new RegExp(`observation ${ids.late} was not known yet`), 'no look-ahead');
  assert.match(dropped, new RegExp(`observation ${ids.other} is about AMD, not NVDA`));
  assert.match(dropped, /observation 999999 does not exist/);
  assert.deepEqual(council.get(out.recorded[0].id).roles.agent.bull.map(c => c.claim), ['quote is fresh']);

  const uncited = ingestProposals(store, council, run([idea(ids, { symbol: 'NVDA', side: 'sell', bull: [{ claim: 'vibes', evidence: [] }] })]), { at: T0 });
  assert.match(uncited.rejected[0].reasons[0], /no cited case for the idea/);
}

// Context from MCP tools or pages is kept, labelled unverified, and never moves the verdict.
{
  const a = market(), b = market();
  const plain = ingestProposals(a.store, a.council, run([idea(a.ids)]), { at: T0 }).recorded[0];
  const withContext = ingestProposals(b.store, b.council, run([idea(b.ids, {
    context: [{ claim: 'large wallet bought 2M', source: 'mcp:get_stock_token_flow' }, { claim: 'no source' }] })]), { at: T0 }).recorded[0];
  assert.equal(withContext.verdict, plain.verdict, 'context does not change the verdict');
  assert.deepEqual(b.council.get(withContext.id).roles.agent.context, [{ claim: 'large wallet bought 2M', source: 'mcp:get_stock_token_flow', verified: false }]);
}

// Claim stuffing: however many claims an agent cites, its case counts once per side.
{
  // Rules: bull "pool healthy" (1) vs bear "unvalidated" + "fee assumed" (2). The agent case adds one: 2 vs 2 = watch.
  const { store, council, ids } = market({ feeSource: 'assumed 30 bps (hook)' });
  const many = Array.from({ length: 8 }, (_, i) => ({ claim: `reason ${i}`, evidence: [ids.quote] }));
  const out = ingestProposals(store, council, run([idea(ids, { bull: many })]), { at: T0 });
  assert.equal(out.recorded[0].verdict, 'watch', 'eight agent claims do not outvote the rules');
}

// An agent cannot lift a risk veto: unconfirmed eligibility or a stale quote still blocks.
{
  const unconfirmed = market({ eligibility: 'unknown' });
  const blocked = ingestProposals(unconfirmed.store, unconfirmed.council, run([idea(unconfirmed.ids)]), { at: T0 }).recorded[0];
  assert.equal(blocked.verdict, 'no_trade');
  assert.ok(blocked.vetoes.some(v => /eligibility/.test(v)));
  const stale = market();
  const later = ingestProposals(stale.store, stale.council, run([idea(stale.ids)]), { at: T0 + 3600 }).recorded[0];
  assert.equal(later.verdict, 'no_trade', 'an hour later the quote is stale');
  assert.ok(later.vetoes.includes('no fresh quote'));
}

// A retried run is a no-op, and malformed payloads are refused whole.
{
  const { store, council, ids } = market();
  ingestProposals(store, council, run([idea(ids)]), { at: T0 });
  const again = ingestProposals(store, council, run([idea(ids)]), { at: T0 + 5 });
  assert.equal(again.recorded.length, 0);
  assert.equal(again.skipped[0].reason, 'already recorded for this run');
  assert.throws(() => ingestProposals(store, council, run([], { schema: 'v0' }), { at: T0 }), /schema council-proposals\/v1/);
  assert.throws(() => ingestProposals(store, council, run([], { run_id: '' }), { at: T0 }), /run_id is required/);
  assert.throws(() => ingestProposals(store, council, run([], { agent: 'Research Bot!' }), { at: T0 }), /short lower-case name/);
  assert.throws(() => ingestProposals(store, council, run(Array(MAX_IDEAS_PER_RUN + 1).fill(idea(ids))), { at: T0 }), /at most 20 ideas/);
}

// The scorecard judges each agent separately from the rules.
{
  const { store, council, ids } = market();
  const call = ingestProposals(store, council, run([idea(ids)]), { at: T0 }).recorded[0];
  const full = council.get(call.id);
  council.accept(call.id, { pre_mortem: 'pool gaps down', acked: full.checklist.map(i => i.id), entry_price: 100, at: T0 + 1 });
  council.close(call.id, { exit_price: 104, at: T0 + 2 });
  assert.deepEqual(Object.keys(council.scorecard().by_source), ['agent:research']);
}

// Journals written before agent proposals existed gain the new columns on open.
{
  const store = openHarnessStore(':memory:');
  store.db.exec(`CREATE TABLE council_calls (id INTEGER PRIMARY KEY, at REAL NOT NULL, symbol TEXT NOT NULL, signal TEXT NOT NULL, side TEXT NOT NULL,
    thesis TEXT NOT NULL, falsifier TEXT NOT NULL, confidence INTEGER NOT NULL, weekend INTEGER NOT NULL DEFAULT 0, verdict TEXT NOT NULL,
    eligibility TEXT NOT NULL, roles TEXT NOT NULL, checklist TEXT NOT NULL, evidence TEXT NOT NULL, digest TEXT NOT NULL,
    owner_action TEXT, owner_at REAL, pre_mortem TEXT, acked TEXT, entry_price REAL, exit_price REAL, closed_at REAL, realized_pct REAL)`);
  const council = createCouncil(store);
  const call = council.propose({ at: T0, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', facts: { quote_fresh: true, pool_health: 'ok' } });
  assert.equal(call.source, 'rules');
  assert.equal(call.run_id, null);
}

// CLI: the agent reads market evidence (never the journal) and hands proposals to the same gate.
{
  const { store, ids } = market();
  const dir = mkdtempSync(join(tmpdir(), 'council-intake-'));
  try {
    const cli = argv => runCouncilCli(argv, { store, now: () => T0 });
    cli(['eligibility', 'CA', 'confirmed']);
    assert.deepEqual(cli(['symbols']), ['AMD', 'NVDA']);
    const evidence = cli(['evidence', '--symbol', 'NVDA']);
    assert.deepEqual(evidence.observations.map(o => o.id).sort(), [ids.quote, ids.pool].sort(), 'only what was known at T0, only NVDA');
    assert.ok(evidence.observations.every(o => !('owner_action' in o) && !('pre_mortem' in o)), 'no journal fields');
    const file = join(dir, 'run.json');
    writeFileSync(file, JSON.stringify(run([idea(ids)])));
    const out = cli(['ingest', file]);
    assert.equal(out.recorded.length, 1);
    assert.equal(cli(['brief']).lines.some(l => l.startsWith('NEW ') && l.includes('NVDA')), true, 'the proposal shows in the owner brief');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
console.log('council intake tests passed');
