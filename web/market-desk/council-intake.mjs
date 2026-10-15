// Gate between a research agent and the owner's journal. An agent does the legwork (reads data, writes a thesis, argues
// both sides) and hands back a proposals file; this code decides what reaches the journal. It never trusts the agent's
// numbers or labels:
//   - every counted claim must cite observation ids that exist in the harness store and were known at intake time;
//   - claims without that evidence are dropped, and claims citing other sources (MCP tools, pages) are kept only as
//     unverified context that never counts toward a verdict;
//   - facts and risk vetoes come from the store and the rules (buildFacts, debate), never from the file;
//   - sizing, verdicts and owner decisions in the file are refused outright;
//   - agent rules are always "unvalidated" until the scorecard says otherwise.
// The result is a proposed call at most. Only the owner's CLI accepts anything, and nothing here trades.
import { buildFacts } from './harness-council.mjs';
import { etClock } from './harness-market.mjs';

export const PROPOSALS_SCHEMA = 'council-proposals/v1';
export const MAX_IDEAS_PER_RUN = 20;
const MAX_CLAIMS_PER_SIDE = 8;
const IDEA_FIELDS = new Set(['symbol', 'side', 'thesis', 'falsifier', 'confidence', 'bull', 'bear', 'context']);
const FORBIDDEN = {
  size_pct: 'agents do not size; sizing comes from harness-risk.mjs', target_pct: 'agents do not size; sizing comes from harness-risk.mjs',
  usd: 'agents do not size; sizing comes from harness-risk.mjs', qty: 'agents do not size; sizing comes from harness-risk.mjs',
  verdict: 'agents do not set verdicts; the rules and debate do', owner_action: 'only the owner decides',
  accept: 'only the owner decides', approved: 'only the owner decides', order: 'Market Desk never places orders',
  facts: 'facts come from the harness store, not the agent', edge_bps: 'agent numbers are not evidence; cite observations',
  signal_status: 'agent rules are unvalidated until the scorecard says otherwise',
};
// Market-wide observations an idea about any symbol may cite.
const SHARED_KINDS = new Set(['futures']);

const text = (value, max) => typeof value === 'string' && value.trim() && value.length <= max;

/** Checks one side's claims against the store. Returns kept claims and the reasons others were dropped. */
function checkClaims(store, claims, symbol, at, side) {
  const kept = [], dropped = [];
  if (claims === undefined) return { kept, dropped };
  if (!Array.isArray(claims)) return { kept, dropped: [`${side} must be a list of claims`] };
  if (claims.length > MAX_CLAIMS_PER_SIDE) dropped.push(`${side}: only the first ${MAX_CLAIMS_PER_SIDE} claims are read`);
  const lookup = store.db.prepare('SELECT id, kind, key, fetched_at FROM observations WHERE id = ?');
  for (const [i, c] of claims.slice(0, MAX_CLAIMS_PER_SIDE).entries()) {
    const label = `${side}[${i}]`;
    if (!c || !text(c.claim, 300)) { dropped.push(`${label}: claim must be text of at most 300 characters`); continue; }
    const ids = Array.isArray(c.evidence) ? c.evidence : [];
    if (!ids.length || !ids.every(Number.isInteger)) { dropped.push(`${label}: no observation ids cited ("${c.claim.slice(0, 60)}")`); continue; }
    const problems = [];
    for (const id of ids) {
      const o = lookup.get(id);
      if (!o) problems.push(`observation ${id} does not exist`);
      else if (o.fetched_at > at) problems.push(`observation ${id} was not known yet`);
      else if (o.key !== symbol && !SHARED_KINDS.has(o.kind)) problems.push(`observation ${id} is about ${o.key}, not ${symbol}`);
    }
    if (problems.length) { dropped.push(`${label}: ${problems.join('; ')}`); continue; }
    kept.push({ claim: c.claim.trim(), evidence: [...new Set(ids)], by: 'agent' });
  }
  return { kept, dropped };
}

/** Validates one idea. Returns { idea } ready for council.propose, or { reasons } when it is refused. */
export function validateIdea(store, raw, { at, agent, runId }) {
  const reasons = [];
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return { reasons: ['idea must be an object'] };
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(FORBIDDEN, key)) reasons.push(`${key} refused: ${FORBIDDEN[key]}`);
    else if (!IDEA_FIELDS.has(key)) reasons.push(`unknown field ${key}`);
  }
  if (typeof raw.symbol !== 'string' || !/^[A-Z0-9][A-Z0-9.:-]{0,23}$/.test(raw.symbol)) reasons.push('symbol must be an upper-case ticker');
  if (raw.side !== 'buy' && raw.side !== 'sell') reasons.push('side must be buy or sell');
  if (!text(raw.thesis, 600)) reasons.push('thesis is required (at most 600 characters)');
  if (!text(raw.falsifier, 300)) reasons.push('falsifier is required: what would prove this wrong (at most 300 characters)');
  if (!Number.isInteger(raw.confidence) || raw.confidence < 0 || raw.confidence > 100) reasons.push('confidence must be an integer 0-100 (it is scored for calibration)');
  if (reasons.length) return { reasons };

  const bull = checkClaims(store, raw.bull, raw.symbol, at, 'bull');
  const bear = checkClaims(store, raw.bear, raw.symbol, at, 'bear');
  const dropped = [...bull.dropped, ...bear.dropped];
  if (!bull.kept.length) return { reasons: ['no cited case for the idea: at least one bull claim must cite store observations', ...dropped] };
  const context = Array.isArray(raw.context)
    ? raw.context.filter(c => c && text(c.claim, 300) && text(c.source, 200)).slice(0, MAX_CLAIMS_PER_SIDE)
      .map(c => ({ claim: c.claim.trim(), source: c.source.trim(), verified: false }))
    : [];
  const dow = etClock(at).dow;
  const facts = buildFacts(store, raw.symbol, at, { signalStatus: 'unvalidated', weekend: dow === 0 || dow === 6 });
  return {
    idea: { at, symbol: raw.symbol, signal: `agent:${agent}`, side: raw.side, thesis: raw.thesis.trim(), falsifier: raw.falsifier.trim(),
      confidence: raw.confidence, facts, agent: { name: agent, run_id: runId, bull: bull.kept, bear: bear.kept, context } },
    dropped,
  };
}

/**
 * Records a research run's proposals. Idempotent per (run_id, symbol, side), so a retried run cannot double-propose.
 * Returns what was recorded, what was refused and why, and what was skipped as a repeat.
 */
export function ingestProposals(store, council, payload, { at }) {
  if (!payload || payload.schema !== PROPOSALS_SCHEMA) throw new Error(`proposals must use schema ${PROPOSALS_SCHEMA}`);
  if (typeof payload.agent !== 'string' || !/^[a-z0-9][a-z0-9_-]{0,47}$/.test(payload.agent)) throw new Error('agent must be a short lower-case name');
  if (typeof payload.run_id !== 'string' || !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(payload.run_id)) throw new Error('run_id is required');
  if (!Array.isArray(payload.ideas)) throw new Error('ideas must be a list');
  if (payload.ideas.length > MAX_IDEAS_PER_RUN) throw new Error(`at most ${MAX_IDEAS_PER_RUN} ideas per run`);
  const seen = new Set(store.db.prepare('SELECT symbol, side FROM council_calls WHERE run_id = ?').all(payload.run_id).map(r => `${r.symbol}:${r.side}`));
  const recorded = [], rejected = [], skipped = [];
  for (const [index, raw] of payload.ideas.entries()) {
    const key = `${raw?.symbol}:${raw?.side}`;
    if (seen.has(key)) { skipped.push({ index, symbol: raw.symbol, reason: 'already recorded for this run' }); continue; }
    const { idea, reasons, dropped = [] } = validateIdea(store, raw, { at, agent: payload.agent, runId: payload.run_id });
    if (!idea) { rejected.push({ index, symbol: raw?.symbol ?? null, reasons }); continue; }
    const call = council.propose(idea);
    seen.add(key);
    recorded.push({ id: call.id, symbol: call.symbol, side: call.side, verdict: call.verdict, dropped_claims: dropped,
      vetoes: call.roles.risk.map(r => r.claim) });
  }
  return { run_id: payload.run_id, agent: payload.agent, at, recorded, rejected, skipped };
}
