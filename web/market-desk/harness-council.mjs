// Council desk: turns harness ideas into recorded calls, a structured debate, a checklist built from the owner's own
// mistakes, and a scorecard that is checked against outcomes. It never calls a broker, never signs and never sends.
// Accepting a call records the owner's decision only. Sizing is never the proposer's: an idea that carries its own
// size is refused, because sizing comes from harness-risk.mjs (see AGENTS.md).
//
// The debate roles are deterministic rules, not model opinions. Each point cites the observation ids it used, so a
// verdict can be traced to the data behind it.
import { createHash } from 'node:crypto';

export const COUNCIL_SCHEMA = 'council/v1';
export const MIN_SAMPLE = 30;
export const STALE_PROPOSAL_S = 24 * 3600;
export const PROPOSER_SIZING_FIELDS = Object.freeze(['size_pct', 'target_pct', 'usd', 'qty']);

export const MISTAKE_TAGS = Object.freeze({
  sized_above_cap: 'Sized above a risk cap or the signal target',
  chased_move: 'Entered after the move had already happened',
  ignored_liquidity: 'Ignored a pool-liquidity or price-impact warning',
  fee_unknown: 'Traded on an assumed or missing fee',
  weekend_gap: 'Held through a weekend or session gap',
  ignored_falsifier: 'Kept holding after the falsifier fired',
  eligibility: 'Acted before confirming eligibility',
  thin_evidence: 'Acted on thin, stale or unvalidated evidence',
  other: 'Other (a note is required)',
});

const SCHEMA = `
CREATE TABLE IF NOT EXISTS council_calls (
  id INTEGER PRIMARY KEY, at REAL NOT NULL, symbol TEXT NOT NULL, signal TEXT NOT NULL, side TEXT NOT NULL,
  thesis TEXT NOT NULL, falsifier TEXT NOT NULL, confidence INTEGER NOT NULL,
  weekend INTEGER NOT NULL DEFAULT 0, verdict TEXT NOT NULL, eligibility TEXT NOT NULL,
  roles TEXT NOT NULL, checklist TEXT NOT NULL, evidence TEXT NOT NULL, digest TEXT NOT NULL,
  owner_action TEXT, owner_at REAL, pre_mortem TEXT, acked TEXT, entry_price REAL,
  exit_price REAL, closed_at REAL, realized_pct REAL, source TEXT NOT NULL DEFAULT 'rules', run_id TEXT);
CREATE TABLE IF NOT EXISTS council_tags (
  id INTEGER PRIMARY KEY, call_id INTEGER NOT NULL REFERENCES council_calls(id), tag TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '', at REAL NOT NULL);`;

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const sha = s => createHash('sha256').update(s).digest('hex');
const parse = (s, fallback) => (s == null ? fallback : JSON.parse(s));

/**
 * Debate roles. Pure: each takes the idea's facts and returns points with the observation ids they rely on.
 * facts: { edge_bps, fee_source, impact_bps, impact_cap_bps, pool_health ('ok'|'watch'|'pulled'|'unknown'),
 *          quote_fresh, move_pct_recent, signal_status, weekend, evidence: [obs ids] }
 */
export function debate(facts) {
  const bull = [], bear = [], risk = [];
  const ev = facts.evidence ?? [];
  if (facts.edge_bps != null && facts.edge_bps > 0) bull.push({ claim: `gross edge ${facts.edge_bps.toFixed(1)} bps`, evidence: ev });
  if (facts.signal_status === 'forward-testing') bull.push({ claim: 'rule is in forward testing', evidence: [] });
  if (facts.pool_health === 'ok') bull.push({ claim: 'pool liquidity healthy', evidence: ev });

  if (facts.fee_source?.startsWith?.('assumed')) bear.push({ claim: `fee is an assumption (${facts.fee_source})`, evidence: ev });
  if (facts.impact_bps != null && facts.impact_cap_bps != null && facts.impact_bps > facts.impact_cap_bps)
    bear.push({ claim: `impact ${facts.impact_bps.toFixed(0)} bps above ${facts.impact_cap_bps} bps cap`, evidence: ev });
  if (facts.pool_health === 'watch') bear.push({ claim: 'pool liquidity is being withdrawn', evidence: ev });
  if (facts.move_pct_recent != null && facts.move_pct_recent >= 2) bear.push({ claim: `already moved ${facts.move_pct_recent.toFixed(1)}% recently`, evidence: ev });
  if (facts.signal_status === 'unvalidated') bear.push({ claim: 'rule has no validation evidence', evidence: [] });
  if (facts.weekend) bear.push({ claim: 'weekend: the underlying is closed and the gap is unpriced', evidence: [] });

  if (facts.eligibility !== 'confirmed') risk.push({ claim: 'eligibility not confirmed for this jurisdiction', veto: true });
  if (facts.pool_health === 'pulled') risk.push({ claim: 'pool liquidity pulled', veto: true });
  // Same rule as harness-risk.mjs: without fresh pool state the order cannot be priced, so it is not assumed healthy.
  else if (facts.pool_health !== 'ok' && facts.pool_health !== 'watch') risk.push({ claim: 'no fresh pool state to price the order', veto: true });
  if (!facts.quote_fresh) risk.push({ claim: 'no fresh quote', veto: true });
  if (facts.sized_over_cap) risk.push({ claim: 'size exceeds a risk cap', veto: true });
  return { bull, bear, risk };
}

/** Verdict from the debate. Any veto blocks; otherwise the bear case must not outweigh the bull case. */
export function verdictFrom(roles) {
  if (roles.risk.some(r => r.veto)) return 'no_trade';
  if (roles.bear.length > roles.bull.length) return 'no_trade';
  if (roles.bear.length === roles.bull.length) return 'watch';
  return 'propose';
}

/** Checklist items: the standing checks, plus one item per mistake the owner has tagged before on this symbol or signal. */
export function checklist(idea, history) {
  const items = [
    { id: 'eligibility', text: 'Eligibility for your jurisdiction is confirmed', standing: true },
    { id: 'falsifier', text: `Falsifier written: ${idea.falsifier || '(missing)'}`, standing: true },
    { id: 'pre_mortem', text: 'Pre-mortem written: "this loses money if ..."', standing: true },
  ];
  const counts = new Map();
  for (const h of history) {
    if (h.symbol !== idea.symbol && h.signal !== idea.signal) continue;
    for (const t of h.tags) counts.set(t, (counts.get(t) ?? 0) + 1);
  }
  for (const [tag, n] of counts) {
    if (tag === 'other' || n < 1) continue;
    items.push({ id: `repeat:${tag}`, text: `You have tagged "${MISTAKE_TAGS[tag]}" ${n} time(s) on this symbol or rule`, repeat: true, tag, times: n });
  }
  return items;
}

/**
 * Builds debate facts from the harness store as of `at`, so every input is point-in-time and traceable to an
 * observation id. Fields the store cannot answer stay null and never count as healthy.
 */
export function buildFacts(store, symbol, at, { signalStatus = 'unvalidated', edgeBps = null, weekend = false, eligibility = 'unknown' } = {}) {
  const q = store.asOf('quote', symbol, at), p = store.asOf('pool', symbol, at);
  const recent = store.history('quote', symbol, at, at - 3600).filter(r => r.fresh);
  const move = recent.length >= 2 ? (recent.at(-1).value.mid / recent[0].value.mid - 1) * 100 : null;
  const evidence = [q?.id, p?.id].filter(Boolean);
  return { edge_bps: edgeBps, fee_source: p?.value?.fee_source ?? null, pool_health: p?.fresh ? 'ok' : 'unknown',
    impact_bps: null, impact_cap_bps: null, quote_fresh: Boolean(q?.fresh), move_pct_recent: move, signal_status: signalStatus,
    weekend, evidence, eligibility };
}

export function createCouncil(store, { eligibility = { jurisdiction: null, status: 'unknown' } } = {}) {
  const { db } = store;
  db.exec(SCHEMA);
  // Journals created before agent proposals existed lack these columns; CREATE TABLE IF NOT EXISTS does not add them.
  const columns = new Set(db.prepare('PRAGMA table_info(council_calls)').all().map(c => c.name));
  if (!columns.has('source')) db.exec("ALTER TABLE council_calls ADD COLUMN source TEXT NOT NULL DEFAULT 'rules'");
  if (!columns.has('run_id')) db.exec('ALTER TABLE council_calls ADD COLUMN run_id TEXT');
  const elig = { jurisdiction: eligibility.jurisdiction, status: eligibility.status ?? 'unknown' };

  const row = id => {
    const r = db.prepare('SELECT * FROM council_calls WHERE id = ?').get(id);
    if (!r) throw new Error(`no council call ${id}`);
    return hydrate(r);
  };
  const tagsOf = id => db.prepare('SELECT tag, note, at FROM council_tags WHERE call_id = ? ORDER BY id').all(id);
  function hydrate(r) {
    return { ...r, weekend: Boolean(r.weekend), roles: parse(r.roles, {}), checklist: parse(r.checklist, []), evidence: parse(r.evidence, []),
      acked: parse(r.acked, []), tags: tagsOf(r.id).map(t => t.tag), tag_rows: tagsOf(r.id) };
  }

  const api = {
    eligibility: elig,

    /** Records a desk proposal with its debate, checklist and an evidence digest. Nothing is traded. */
    propose(idea) {
      for (const field of PROPOSER_SIZING_FIELDS)
        if (idea[field] !== undefined) throw new Error(`${field} is not accepted: sizing comes from harness-risk.mjs, never from the proposer`);
      const roles = debate({ ...idea.facts, eligibility: elig.status });
      const agent = idea.agent ?? null;
      if (agent) roles.agent = { name: agent.name, run_id: agent.run_id, bull: agent.bull ?? [], bear: agent.bear ?? [], context: agent.context ?? [] };
      let verdict = verdictFrom({
        risk: roles.risk,
        bull: [...roles.bull, ...(roles.agent?.bull.length ? [{ claim: 'agent case for' }] : [])],
        bear: [...roles.bear, ...(roles.agent?.bear.length ? [{ claim: 'agent case against' }] : [])],
      });
      if (elig.status !== 'confirmed' && verdict === 'propose') verdict = 'watch';
      const history = api.history();
      const items = checklist(idea, history);
      const digest = sha(JSON.stringify({ symbol: idea.symbol, signal: idea.signal, side: idea.side, facts: idea.facts, agent }));
      const evidence = [...new Set([...(idea.facts?.evidence ?? []), ...(roles.agent ? [...roles.agent.bull, ...roles.agent.bear].flatMap(c => c.evidence) : [])])];
      const id = Number(db.prepare(`INSERT INTO council_calls (at, symbol, signal, side, thesis, falsifier, confidence, weekend,
          verdict, eligibility, roles, checklist, evidence, digest, source, run_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`)
        .run(idea.at, idea.symbol, idea.signal, idea.side, idea.thesis ?? '', idea.falsifier ?? '', clamp(Math.round(idea.confidence ?? 50), 0, 100),
          idea.facts?.weekend ? 1 : 0, verdict, elig.status, JSON.stringify(roles), JSON.stringify(items),
          JSON.stringify(evidence), digest, agent ? `agent:${agent.name}` : 'rules', agent?.run_id ?? null).lastInsertRowid);
      store.decide({ at: idea.at, signal: `council:${idea.signal}`, key: idea.symbol, action: idea.side, status: verdict,
        reasons: [...roles.risk.map(r => r.claim), ...roles.bear.map(b => b.claim)], inputs: evidence, detail: { call_id: id, source: agent ? `agent:${agent.name}` : 'rules' } });
      return row(id);
    },

    /** Owner accepts a call. Needs a pre-mortem and every checklist item acknowledged. Records a decision only. */
    accept(id, { pre_mortem, acked = [], entry_price, at }) {
      const c = row(id);
      if (c.owner_action) throw new Error(`call ${id} already ${c.owner_action}`);
      if (!pre_mortem || !String(pre_mortem).trim()) throw new Error('a pre-mortem is required before accepting');
      const missing = c.checklist.filter(i => !acked.includes(i.id)).map(i => i.id);
      if (missing.length) throw new Error(`checklist not acknowledged: ${missing.join(', ')}`);
      if (!(entry_price > 0)) throw new Error('entry_price must be a positive number');
      db.prepare(`UPDATE council_calls SET owner_action = 'accepted', owner_at = ?, pre_mortem = ?, acked = ?, entry_price = ? WHERE id = ?`)
        .run(at, String(pre_mortem).trim(), JSON.stringify(acked), entry_price, id);
      return row(id);
    },

    reject(id, { at, reason = '' }) {
      const c = row(id);
      if (c.owner_action) throw new Error(`call ${id} already ${c.owner_action}`);
      db.prepare(`UPDATE council_calls SET owner_action = 'rejected', owner_at = ?, pre_mortem = ? WHERE id = ?`).run(at, reason, id);
      return row(id);
    },

    /** Proposals with no owner action after STALE_PROPOSAL_S become "ignored", so overrides can be counted. */
    expire(now) {
      return Number(db.prepare(`UPDATE council_calls SET owner_action = 'ignored', owner_at = ? WHERE owner_action IS NULL AND at < ?`)
        .run(now, now - STALE_PROPOSAL_S).changes);
    },

    /** Mistake tag with a note. Required note for "other". */
    tag(id, tag, { note = '', at }) {
      if (!Object.hasOwn(MISTAKE_TAGS, tag)) throw new Error(`unknown tag ${tag}`);
      if (tag === 'other' && !String(note).trim()) throw new Error('"other" needs a note');
      row(id);
      db.prepare('INSERT INTO council_tags (call_id, tag, note, at) VALUES (?, ?, ?, ?)').run(id, tag, note, at);
      return tagsOf(id);
    },

    /** Closes an accepted call with its exit price. Realized % is signed for the call's side. */
    close(id, { exit_price, at }) {
      const c = row(id);
      if (c.owner_action !== 'accepted') throw new Error(`call ${id} was not accepted`);
      if (c.closed_at) throw new Error(`call ${id} already closed`);
      if (!(exit_price > 0)) throw new Error('exit_price must be a positive number');
      const sign = c.side === 'sell' ? -1 : 1;
      const realized = Math.round(sign * (exit_price / c.entry_price - 1) * 1e6) / 1e4;
      db.prepare('UPDATE council_calls SET exit_price = ?, closed_at = ?, realized_pct = ? WHERE id = ?').run(exit_price, at, realized, id);
      return row(id);
    },

    get: row,

    history() {
      return db.prepare('SELECT * FROM council_calls ORDER BY id').all().map(hydrate);
    },

    /** What the owner did wrong before on this symbol or rule, most frequent first. */
    repeatWarnings(idea) {
      const counts = new Map();
      for (const h of api.history()) {
        if (h.symbol !== idea.symbol && h.signal !== idea.signal) continue;
        for (const t of h.tags) counts.set(t, (counts.get(t) ?? 0) + 1);
      }
      return [...counts].sort((a, b) => b[1] - a[1]).map(([tag, times]) => ({ tag, times, meaning: MISTAKE_TAGS[tag] }));
    },

    /** Scorecard: followed vs overridden, hit rate and average return, by signal, role and tag; calibration by confidence band. */
    scorecard() {
      const all = api.history();
      const closed = all.filter(c => c.closed_at);
      const stat = list => {
        const n = list.length, wins = list.filter(c => c.realized_pct > 0).length;
        const avg = n ? list.reduce((s, c) => s + c.realized_pct, 0) / n : null;
        return { n, hit_rate: n ? wins / n : null, avg_return_pct: avg, low_sample: n < MIN_SAMPLE };
      };
      const by = (list, keyFn) => {
        const groups = {};
        for (const c of list) for (const k of keyFn(c)) (groups[k] ??= []).push(c);
        return Object.fromEntries(Object.entries(groups).map(([k, v]) => [k, stat(v)]));
      };
      const tagCounts = {};
      for (const c of all) for (const t of c.tag_rows) tagCounts[t.tag] = (tagCounts[t.tag] ?? 0) + 1;
      const bands = {};
      for (const c of closed) {
        const band = `${Math.floor(c.confidence / 10) * 10}-${Math.floor(c.confidence / 10) * 10 + 9}`;
        (bands[band] ??= []).push(c);
      }
      const calibration = Object.fromEntries(Object.entries(bands).sort().map(([b, v]) => [b, { ...stat(v), stated_mid_pct: Number(b.split('-')[0]) + 5 }]));
      const followed = closed.filter(c => c.owner_action === 'accepted');
      const overridden = closed.filter(c => c.owner_action !== 'accepted' && c.verdict === 'propose');
      return {
        sample: { calls: all.length, closed: closed.length, min_sample: MIN_SAMPLE },
        overall: stat(closed),
        followed_desk: stat(followed),
        overrode_or_ignored_proposal: stat(overridden),
        by_signal: by(closed, c => [c.signal]),
        by_role_verdict: by(closed, c => [c.verdict]),
        by_source: by(closed, c => [c.source]),
        by_tag: Object.fromEntries(Object.entries(tagCounts).map(([t, n]) => [t, { tagged_calls: n }])),
        calibration,
        note: closed.length < MIN_SAMPLE ? `only ${closed.length} closed calls; figures are not meaningful yet` : null,
      };
    },

    /** Morning brief: only what changed since `since`. Says so in one line when nothing did. */
    brief(since, now) {
      const all = api.history();
      const fresh = all.filter(c => c.at >= since);
      const outcomes = all.filter(c => c.closed_at && c.closed_at >= since);
      const pending = all.filter(c => c.owner_action === null && c.verdict === 'propose');
      const lines = [];
      for (const c of fresh) lines.push(`NEW ${c.verdict.toUpperCase()}: ${c.side} ${c.symbol} [${c.signal}] (${c.thesis || 'no thesis'})`);
      for (const c of outcomes) lines.push(`CLOSED: ${c.symbol} ${c.realized_pct.toFixed(2)}% (${c.signal})`);
      if (pending.length) lines.push(`PENDING YOUR DECISION: ${pending.length} proposal(s)`);
      return { at: now, since, changed: lines.length > 0, lines: lines.length ? lines : ['Nothing changed since the last brief.'] };
    },

    /** Shared memory for a team: a portable snapshot of calls, tags and post-mortems, without the live database. */
    exportJournal(team) {
      const calls = api.history().map(({ tag_rows, roles, checklist, evidence, ...c }) => ({ ...c, tags: tag_rows }));
      const body = { schema: COUNCIL_SCHEMA, team, calls };
      return { ...body, digest: sha(JSON.stringify(body)) };
    },

    /** Imports calls from another desk, deduplicated by digest. Returns counts. */
    importJournal(snapshot) {
      if (snapshot.schema !== COUNCIL_SCHEMA) throw new Error(`unsupported schema ${snapshot.schema}`);
      const have = new Set(api.history().map(c => c.digest));
      let added = 0, skipped = 0;
      for (const c of snapshot.calls) {
        if (have.has(c.digest)) { skipped++; continue; }
        const id = Number(db.prepare(`INSERT INTO council_calls (at, symbol, signal, side, thesis, falsifier, confidence, weekend, verdict,
            eligibility, roles, checklist, evidence, digest, owner_action, owner_at, pre_mortem, acked, entry_price, exit_price, closed_at, realized_pct,
            source, run_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, '{}', '[]', '[]', ?, ?, ?, ?, '[]', ?, ?, ?, ?, ?, ?)`)
          .run(c.at, c.symbol, c.signal, c.side, c.thesis, c.falsifier, c.confidence, c.weekend ? 1 : 0, c.verdict, c.eligibility,
            c.digest, c.owner_action, c.owner_at, c.pre_mortem, c.entry_price, c.exit_price, c.closed_at, c.realized_pct,
            c.source ?? 'rules', c.run_id ?? null).lastInsertRowid);
        for (const t of c.tags ?? []) db.prepare('INSERT INTO council_tags (call_id, tag, note, at) VALUES (?, ?, ?, ?)').run(id, t.tag, t.note ?? '', t.at);
        have.add(c.digest); added++;
      }
      return { added, skipped };
    },
  };
  return api;
}
