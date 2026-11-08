// Dreaming (2026-11-08): the offline pass that reorganizes memory against ground truth, on a cadence, while nobody is
// waiting on an answer. Each pass:
//   correct   checks recent episodes against the turn records and the evidence store (an outcome the trace contradicts
//             is fixed; a handle the store no longer holds is dropped), keeping what changed and why;
//   derive    turns graded results into header entries: a promoted trigger or a supported hypothesis is a confirmed
//             rule, a deprecated trigger or an unsupported hypothesis a confirmed trap, a recent episode's next step an
//             unconfirmed plan, a stance a recent handoff carried an unconfirmed stance with the handles it cites;
//   demote    moves entries out of the header when their ground fell away or they stayed unconfirmed too long,
//             leaving a link;
//   improve   runs the gated policy cycle when the owner-acknowledged critic allows it;
//   revise    when the instruction that writes reflections keeps producing invalid ones, proposes a new version of it
//             and promotes it only if it beats the one in force on a replay of recent turns.
// Every pass is appended to <home>/dreams.jsonl (0600).
import { appendFileSync, existsSync, readFileSync, chmodSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { typedCall, jsonIn } from './typed-call.mjs';

export const STALE_DAYS = 14, PLAN_DAYS = 7, REVISE_MIN = 20, REVISE_RATE = 0.25, REPLAY = 10;
const pct = v => (Number.isFinite(v) ? `${Math.round(v * 100)}%` : 'n/a');

export function createDreaming({ home, episodes, traces, evidence = null, research = null, reputation = null, handoffs = null, deskState, loop = null, critic = null, policy = null, modelCall = null, now = () => Date.now() }) {
  const sec = () => Math.floor(now() / 1000), logPath = join(home, 'dreams.jsonl');
  const log = () => (existsSync(logPath) ? readFileSync(logPath, 'utf8').trim().split('\n').filter(Boolean).map(l => JSON.parse(l)) : []);

  function correct(out) {
    const record = new Map(traces.list().filter(t => t.source === 'trace').map(t => [`${t.thread_id}\u0000${t.question}`, t]));
    for (const e of episodes.recent(100)) {
      const t = record.get(`${e.thread_id}\u0000${e.question}`), fixes = {};
      if (t?.outcome && t.outcome !== 'interrupted' && t.outcome !== e.outcome) fixes.outcome = t.outcome;
      if (evidence) { const kept = e.handles.filter(h => { try { evidence.get(h); return true; } catch { return false; } }); if (kept.length !== e.handles.length) fixes.handles = kept; }
      if (Object.keys(fixes).length) { episodes.correct(e.id, fixes, 'checked against the turn record and the evidence store'); out.corrected.push({ episode: e.id, ...fixes }); }
    }
  }

  async function derive(out) {
    const keep = new Set();
    for (const tr of reputation?.reputation({}).triggers ?? []) {
      const l = tr.lifecycle, key = `trigger:${tr.trigger}`;
      if (l?.status === 'promoted') { deskState.note({ key, kind: 'rule', status: 'confirmed', text: `${tr.trigger} has held: ${l.hits} of ${l.n} attributed hits against a ${pct(l.base)} base rate`, evidence: [key], source: { type: 'trigger' } }); keep.add(key); out.derived.push(key); }
      else if (l?.status === 'deprecated') { deskState.note({ key, kind: 'trap', status: 'confirmed', text: `Do not act on ${tr.trigger}: ${l.hits} of ${l.n} attributed hits, below its ${pct(l.base)} base rate`, evidence: [key], source: { type: 'trigger' } }); keep.add(key); out.derived.push(key); }
    }
    for (const h of (research?.list().hypotheses ?? []).slice(0, 20)) {
      const g = await research.grade({ id: h.id }).catch(() => null), key = `hypothesis:${h.id}`;
      if (g?.status === 'supported') { deskState.note({ key, kind: 'rule', status: 'confirmed', text: `${h.statement} (held out of sample)`, evidence: [key], source: { type: 'hypothesis' } }); keep.add(key); out.derived.push(key); }
      else if (g?.status === 'not_supported') { deskState.note({ key, kind: 'trap', status: 'confirmed', text: `Not so: ${h.statement} (failed out of sample)`, evidence: [key], source: { type: 'hypothesis' } }); keep.add(key); out.derived.push(key); }
    }
    const latest = new Map();
    for (const e of episodes.recent(60)) if (e.next && e.outcome === 'answered' && e.handles.length && sec() - e.at < PLAN_DAYS * 86400 && !latest.has(e.entity)) latest.set(e.entity, e);
    for (const s of handoffs?.recentStances?.() ?? []) {
      if (!s.evidence_ids?.length) continue;
      const key = `stance:${createHash('sha256').update(s.statement).digest('hex').slice(0, 12)}`;
      deskState.note({ key, kind: 'stance', status: 'unconfirmed', text: s.statement, evidence: s.evidence_ids, source: { type: 'handoff', id: s.packet } }); keep.add(key); out.derived.push(key);
    }
    for (const [entity, e] of latest) { const key = `plan:${entity}`; deskState.note({ key, kind: 'plan', status: 'unconfirmed', text: `${entity}: ${e.next}`, evidence: e.handles.slice(0, 2), source: { type: 'episode', id: e.id } }); keep.add(key); out.derived.push(key); }
    return keep;
  }

  function demote(out, keep) {
    for (const e of deskState.entries()) {
      const source = e.key.split(':')[0];
      if (['trigger', 'hypothesis'].includes(source) && !keep.has(e.key)) { deskState.demote(e.key, 'its graded ground no longer holds'); out.demoted.push(e.key); }
      else if (e.status !== 'confirmed' && sec() - e.seen > STALE_DAYS * 86400) { deskState.demote(e.key, `not confirmed in ${STALE_DAYS} days`); out.demoted.push(e.key); }
    }
  }

  /** Replay recent turns through a reflection instruction: how many come back valid on the first attempt. */
  async function replayScore(instruction, inputs) {
    let ok = 0;
    for (const e of inputs) { const r = await episodes.reflect({ question: e.question, tools: e.tools, outcome: e.outcome, answer: e.answer_excerpt, modelCall, instruction }); if (r.by === 'model' && r.attempts === 1) ok++; }
    return ok;
  }
  async function revise(out) {
    const recent = episodes.recent(50), failed = recent.filter(e => e.reflection_error), rate = recent.length ? failed.length / recent.length : 0;
    out.reflection = { episodes: recent.length, failed: failed.length, rate: Math.round(rate * 1000) / 1000 };
    if (!policy || !modelCall || recent.length < REVISE_MIN || rate < REVISE_RATE) return;
    const current = policy.incumbent('prompt:reflection').body.text;
    const t = await typedCall({ modelCall, effort: 'medium', retries: 1, parse: text => {
      const j = jsonIn(text);
      if (j.error) return { ok: false, error: j.error };
      try { policy.validateCandidate({ artifact: 'prompt:reflection', changes: { text: j.value?.text }, origin: 'loop' }); } catch (e) { return { ok: false, error: e.message }; }
      return { ok: true, value: j.value };
    }, messages: [
      { role: 'system', content: 'You revise the instruction that makes a research desk write reflections, because too many come back invalid. Keep its hard rules (JSON only; no figures or prices) and its three fields. Change how it asks, not what it requires. Reply with JSON only: {"text":"the full new instruction","rationale":"one sentence"}.' },
      { role: 'user', content: `Current instruction:\n${current}\n\nRecent validation failures:\n${failed.slice(0, 8).map(e => `- ${e.reflection_error}`).join('\n')}` }] });
    if (!t.ok) { out.prompt = { proposed: false, reason: t.error }; return; }
    const c = policy.propose({ artifact: 'prompt:reflection', changes: { text: t.value.text }, rationale: t.value.rationale ?? 'reflections kept failing validation', evidence: { failed: failed.length, of: recent.length }, origin: 'loop', operator: 'update' });
    const inputs = recent.filter(e => e.answer_excerpt).slice(0, REPLAY);
    const [inc, cand] = [await replayScore(current, inputs), await replayScore(c.body.text, inputs)];
    const promote = inputs.length >= 5 && cand > inc;
    policy.decide(c.id, { promote, gate: { decision: promote ? 'promoted' : 'rejected', reason: `valid first-attempt reflections on ${inputs.length} replayed turns: ${cand} against ${inc}`, replay: { incumbent: inc, candidate: cand, cases: inputs.length } }, critic_sha: 'replay' });
    out.prompt = { proposed: true, version: c.version, decision: promote ? 'promoted' : 'rejected', incumbent: inc, candidate: cand, cases: inputs.length };
  }

  /** One dreaming pass. */
  async function dream({ improve = true, signal } = {}) {
    const out = { at: sec(), corrected: [], derived: [], demoted: [], improve: null, reflection: null, prompt: null };
    correct(out);
    const keep = await derive(out);
    demote(out, keep);
    signal?.throwIfAborted();
    if (improve && loop && critic) { const c = critic.check(); out.improve = c.ok ? await loop.cycle({ limit: 2, signal }).then(r => ({ artifacts: r.artifacts, results: r.results.map(x => ({ artifact: x.artifact, outcome: x.gate?.decision ?? x.skipped })) })).catch(e => ({ error: String(e.message).slice(0, 160) })) : { skipped: c.reason }; }
    await revise(out).catch(e => { out.prompt = { error: String(e.message).slice(0, 160) }; });
    appendFileSync(logPath, JSON.stringify(out) + '\n', { mode: 0o600 });
    chmodSync(logPath, 0o600);
    return out;
  }
  const lastAt = () => log().at(-1)?.at ?? null;
  return { dream, log, lastAt };
}
