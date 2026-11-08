// The improvement loop (2026-11-08): trajectory distillation into the desk's policy artifacts, with a promotion gate.
//   mine     Turn traces are sorted into passes (answered, numbers verified, no tool failed, data read) and failures
//            (unverifiable numbers, a failed tool, an error), and attributed to the playbook and the map groups they
//            exercised. Each artifact gets a contrastive packet: what its passing turns asked and did against its failing ones.
//   propose  One model call rewrites only the artifact's editable fields from that packet; the store refuses anything else.
//   gate     The candidate must beat the incumbent before it is promoted: paired on the golden routing suite (each case
//            routed under both) and on replay of historical passing turns (still reaching the group that answered them).
//            Rejection keeps the incumbent; promotion is undone by version.
// Revision is minimal (after SPAR): none, reinforce, add a condition (append a clause, remove nothing), and only then
// update (rewrite a field), which must clear a higher golden bar. Most evidence should narrow, not rewrite.
// The critic stays outside: the gate runs only under the owner-acknowledged critic (critic.mjs), and nothing here writes
// the golden suite, the grounding checker or the judge's labels. Cadence follows the truest reward: routing fields
// change at eval cadence; advice (playbook steps and answers) only on forward grades, at least 20 graded outcomes and
// 14 days after the last advisory change, because a loop faster than its reward optimizes the checkable.
import { EDITABLE, parseArtifact } from './policy-store.mjs';
import { groupById, groupOf } from '../core/tool-map.mjs';
import { PLAYBOOKS } from '../core/playbooks.mjs';
import { typedCall, jsonIn } from './typed-call.mjs';
import { splitOf } from './report.mjs';

export const OPERATORS = Object.freeze(['none', 'reinforce', 'add_condition', 'update']);

/** True when every changed field keeps its old content: an appended clause, an added line; nothing removed. */
export function isNarrowing(before, changes) {
  return Object.entries(changes).every(([f, v]) => (typeof before[f] === 'string' ? typeof v === 'string' && v.includes(before[f].trim()) : Array.isArray(before[f]) ? Array.isArray(v) && before[f].every(x => v.includes(x)) : false));
}

export const MIN_FAILURES = 3, MIN_FORWARD_GRADED = 20, ADVISORY_COOLDOWN_DAYS = 14;
const DESK_ONLY = new Set(['load_tools', 'zoom_evidence', 'launcher_search', 'load_playbook', 'html_render', 'visualize_data', 'create_card', 'update_card', 'list_cards', 'pin_evidence']);

// A tool error that says the source was down, slow or refusing is external: the policy did not cause it.
export const EXTERNAL_ERROR = /HTTP (5\d\d|429|451)|timed? ?out|ETIMEDOUT|ECONNRESET|ECONNREFUSED|ENOTFOUND|EAI_AGAIN|rate.?limit|usage limit|unavailable|not answering|aborted/i;

/** Pass, fail or neutral, attributed before it may teach anything (after SPAR): a turn that read no data says nothing
 * about routing or advice, and a turn whose only failure was a source being down is external evidence, not a failure. */
export function classifyTurn(t) {
  const data = t.tools.filter(x => !DESK_ONLY.has(x.name)), errors = t.tools.filter(x => x.error);
  if (t.outcome === 'error' || t.outcome === 'interrupted') return { pass: false, failure: t.outcome };
  if (t.feedback?.vote === 'down') return { pass: false, failure: 'downvoted', reason: t.feedback.reason };
  if (errors.length && errors.every(x => EXTERNAL_ERROR.test(x.error_text ?? ''))) return { pass: null, failure: null, attribution: 'external' };
  if (errors.length) return { pass: false, failure: 'tool_error' };
  if (!data.length) return { pass: null, failure: null };
  if (t.outcome === 'unverified') return { pass: false, failure: 'unverified' };
  if (t.outcome === 'partial') return { pass: false, failure: 'unverified' }; // some claims shipped marked unverified
  return { pass: true, failure: null };
}

/** The artifacts a turn exercised: its playbook, and the groups it loaded or read data through. A group reached only by
 * presentation or desk plumbing (a visual, a card, a zoom) is not credited or blamed for what the data turn did. */
export function exercised(t) {
  const groups = new Set([...(t.groups ?? []), ...t.tools.filter(x => !DESK_ONLY.has(x.name)).map(x => groupOf(x.name)).filter(Boolean)]);
  return [...(t.playbook ? [`playbook:${t.playbook}`] : []), ...[...groups].map(g => `map:${g}`)];
}

/** Contrastive packets per artifact: passes against failures, failure modes counted. */
export function mine(turns) {
  const by = new Map();
  for (const t of turns) {
    const c = classifyTurn(t);
    if (c.attribution === 'external') for (const a of exercised(t)) { if (!by.has(a)) by.set(a, { artifact: a, passes: [], failures: [], by_failure: {}, external: 0 }); by.get(a).external++; }
    if (c.pass === null) continue;
    for (const a of exercised(t)) {
      if (!by.has(a)) by.set(a, { artifact: a, passes: [], failures: [], by_failure: {}, external: 0 });
      const p = by.get(a), row = { id: t.id, question: t.question.slice(0, 300), tools: t.tools.map(x => x.name + (x.error ? ' (failed)' : '')), version: t.policy?.[a] ?? 0 };
      if (c.pass) p.passes.push(row); else { p.failures.push({ ...row, failure: c.failure, ...(c.reason ? { reason: c.reason } : {}) }); p.by_failure[c.failure] = (p.by_failure[c.failure] ?? 0) + 1; }
    }
  }
  return [...by.values()].filter(p => p.passes.length + p.failures.length).map(p => ({ ...p, turns: p.passes.length + p.failures.length, failure_rate: Math.round(p.failures.length / (p.passes.length + p.failures.length) * 1000) / 1000 }))
    .sort((a, b) => b.failures.length - a.failures.length);
}

/** What forward grading says about an artifact's turns, per version: frozen hypotheses graded since, flow triggers graded. */
export async function forwardRecord(artifact, turns, { gradeHypothesis = async () => null, triggerRecord = () => null } = {}) {
  const byVersion = {}, seenTriggers = new Set();
  for (const t of turns.filter(x => exercised(x).includes(artifact))) {
    const v = t.policy?.[artifact] ?? 0, r = (byVersion[v] ??= { graded: 0, good: 0 });
    for (const ref of t.refs ?? []) {
      if (ref.hypothesis) { const g = await gradeHypothesis(ref.hypothesis).catch(() => null); if (g && g.status !== 'pending') { r.graded++; if (g.status === 'supported') r.good++; } }
      else if (ref.trigger && !seenTriggers.has(`${v}:${ref.trigger}`)) { seenTriggers.add(`${v}:${ref.trigger}`); const rep = triggerRecord(ref.trigger); if (rep?.graded) { r.graded += rep.graded; r.good += rep.hit; } }
    }
  }
  return byVersion;
}

function packetText(packet, max = 12) {
  const rows = (l, label) => l.slice(0, max).map(r => `- ${label}: "${r.question}" → ${r.tools.join(', ') || 'no tools'}${r.failure ? ` [${r.failure}${r.reason ? `: ${r.reason}` : ''}]` : ''}`).join('\n');
  return `${packet.passes.length} passing and ${packet.failures.length} failing turns (${Object.entries(packet.by_failure).map(([k, v]) => `${v} ${k}`).join(', ') || 'none'}).\n${rows(packet.failures, 'FAILED')}\n${rows(packet.passes, 'passed')}`;
}

export function createPolicyLoop({ store, critic, traces, modelCall, routeCase, goldenCases = [], forward = {}, now = () => Date.now() }) {
  const days = t => (now() / 1000 - t) / 86400;

  /** Ask the model for a candidate rewrite of one artifact from its packet; only its editable fields, nothing else. */
  async function propose({ artifact, packet, advisory = false }) {
    const { kind, id } = parseArtifact(artifact), inc = store.incumbent(artifact);
    if (packet.failures.length < MIN_FAILURES) return { artifact, skipped: `only ${packet.failures.length} failing turns; at least ${MIN_FAILURES} are needed to learn from` };
    const fields = advisory ? [...EDITABLE[kind].routing, ...EDITABLE[kind].advisory] : EDITABLE[kind].routing;
    if (!fields.length) return { artifact, skipped: 'nothing editable at this cadence' };
    const context = kind === 'map' ? `Tool-map group ${id} (${groupById(id).title}); its tools: ${groupById(id).tools.join(', ')}.` : kind === 'playbook' ? `Playbook ${id} (${PLAYBOOKS.find(p => p.id === id).title}).` : 'Recall judge setting.';
    const typed = await typedCall({ modelCall, effort: 'medium', retries: 2, parse: text => {
      const j = jsonIn(text);
      if (j.error) return { ok: false, error: j.error };
      const v = j.value;
      if (!OPERATORS.includes(v?.operator)) return { ok: false, error: `operator must be one of ${OPERATORS.join(', ')}` };
      if (['none', 'reinforce'].includes(v.operator)) return { ok: true, value: v };
      if (!v.changes || typeof v.changes !== 'object' || !Object.keys(v.changes).length) return { ok: false, error: 'changes must name at least one field' };
      const stray = Object.keys(v.changes).filter(f => !fields.includes(f));
      if (stray.length) return { ok: false, error: `only these fields may change: ${fields.join(', ')} (not ${stray.join(', ')})` };
      try { store.validateCandidate({ artifact, changes: v.changes, origin: 'loop' }); } catch (e) { return { ok: false, error: e.message }; }
      return { ok: true, value: v };
    }, messages: [
      { role: 'system', content: `You improve one artifact of a research desk's routing policy from its recorded turns. ${context} You may change only these fields: ${fields.join(', ')}. Keep what the passing turns relied on. Choose the smallest revision that fits, in this order: none (the failures are not this artifact's fault), reinforce (the passing turns support it as it is), add_condition (append a clause or a line and remove nothing, e.g. narrow \"not\" or add \"except when …\"), update (rewrite a field, only if no added condition can express it). Do not invent tools or groups. Reply with JSON only: {"operator":"none|reinforce|add_condition|update","changes":{field: new value},"rationale":"one or two sentences naming the failing turns it addresses"}.` },
      { role: 'user', content: `Current ${artifact}: ${JSON.stringify(Object.fromEntries(fields.map(f => [f, inc.body[f]])))}\n\nTurns:\n${packetText(packet)}` }] });
    if (!typed.ok) return { artifact, skipped: `no valid candidate after ${typed.attempts} attempts: ${typed.error}` };
    const v = typed.value;
    if (v && ['none', 'reinforce'].includes(v.operator)) return { artifact, operator: v.operator, skipped: `${v.operator}: ${String(v.rationale ?? '').slice(0, 200) || 'no change'}` };
    if (!v?.changes || typeof v.changes !== 'object') return { artifact, skipped: 'the model gave no usable candidate' };
    const changes = Object.fromEntries(Object.entries(v.changes).filter(([f]) => fields.includes(f)));
    const operator = v.operator === 'add_condition' && isNarrowing(inc.body, changes) ? 'add_condition' : 'update';
    try { return { artifact, candidate: store.propose({ artifact, changes, rationale: v.rationale ?? '', evidence: { passes: packet.passes.slice(0, 20).map(r => r.id), failures: packet.failures.slice(0, 20).map(r => r.id), by_failure: packet.by_failure, external: packet.external ?? 0, claimed: v.operator ?? null }, origin: 'loop', operator }) }; }
    catch (e) { return { artifact, skipped: `the candidate was refused: ${e.message}` }; }
  }

  /** Route each case under incumbent and candidate overlays; a case counts for whichever reached one of its tools. */
  async function paired(cases, incumbentPolicy, candidatePolicy, signal) {
    const rows = [];
    for (const k of cases) {
      signal?.throwIfAborted();
      const [a, b] = [await routeCase(k.question, incumbentPolicy), await routeCase(k.question, candidatePolicy)];
      rows.push({ id: k.id, incumbent: a.tool, candidate: b.tool, incumbent_ok: k.ok(a), candidate_ok: k.ok(b), error: a.error || b.error || null });
    }
    return { cases: rows.length, errors: rows.filter(r => r.error).map(r => ({ id: r.id, error: String(r.error).slice(0, 160) })), incumbent_correct: rows.filter(r => r.incumbent_ok).length, candidate_correct: rows.filter(r => r.candidate_ok).length,
      wins: rows.filter(r => r.candidate_ok && !r.incumbent_ok).map(r => r.id), losses: rows.filter(r => r.incumbent_ok && !r.candidate_ok).map(r => r.id), rows };
  }

  const void_ = (id, report, reason) => ({ ...report, decision: 'not_run', reason });

  /** Gate one candidate: critic, cadence, golden suite, replay; then promote or reject, with the full report kept. */
  async function gate({ id, minGain = 1, replayLimit = 30, signal } = {}) {
    const c = store.get(id), artifact = c.artifact, inc = store.incumbent(artifact), report = { artifact, candidate_version: c.version, incumbent_version: inc.version, cadence: c.cadence };
    const cr = critic.check();
    if (!cr.ok) return { ...report, decision: 'not_run', reason: cr.reason };
    report.critic_sha = cr.sha256;
    const turns = traces.list();
    if (c.cadence === 'market') {
      const fwd = (await forwardRecord(artifact, turns, forward))[inc.version] ?? { graded: 0, good: 0 }, last = store.lastPromotion(artifact);
      report.forward_incumbent = fwd;
      if (last && days(last) < ADVISORY_COOLDOWN_DAYS) return { ...report, decision: 'not_run', reason: `the last change to ${artifact} was ${days(last).toFixed(1)} days ago; advice changes at most every ${ADVISORY_COOLDOWN_DAYS} days` };
      if (fwd.graded < MIN_FORWARD_GRADED) return { ...report, decision: 'not_run', reason: `advice changes at the market's cadence: the incumbent has ${fwd.graded} forward-graded outcomes; ${MIN_FORWARD_GRADED} are needed before it can be judged` };
    }
    const incPolicy = store.active(), candPolicy = store.overlayWith(artifact, c.body);
    // The gate sees only its split; the held-out third is for reports (report.mjs), never for promotion.
    report.golden = await paired(goldenCases.filter(k => splitOf(k.id) === 'gate').map(k => ({ id: k.id, question: k.question, ok: r => k.tools.includes(r.tool) })), incPolicy, candPolicy, signal);
    const replayTurns = turns.filter(t => classifyTurn(t).pass && exercised(t).includes(artifact)).slice(0, replayLimit);
    // A route that failed (the provider down or out of quota) is external evidence: the comparison is void, not lost.
    if (report.golden.errors.length) return void_(id, report, `${report.golden.errors.length} golden routes failed (${report.golden.errors[0].error}); the comparison is void and the candidate stays a candidate`);
    report.replay = await paired(replayTurns.map(t => { const want = new Set(t.tools.map(x => groupOf(x.name)).filter(Boolean)); return { id: t.id, question: t.question, ok: r => !!r.tool && want.has(groupOf(r.tool)) }; }), incPolicy, candPolicy, signal);
    if (report.replay.errors.length) return void_(id, report, `${report.replay.errors.length} replay routes failed (${report.replay.errors[0].error}); the comparison is void and the candidate stays a candidate`);
    const need = c.cadence === 'market' ? 0 : minGain + (c.operator === 'update' ? 1 : 0);
    report.operator = c.operator ?? null;
    const gain = report.golden.candidate_correct - report.golden.incumbent_correct, replayOk = report.replay.candidate_correct >= report.replay.incumbent_correct;
    const promote = gain >= need && replayOk;
    report.decision = promote ? 'promoted' : 'rejected';
    report.reason = promote ? `golden ${report.golden.candidate_correct} vs ${report.golden.incumbent_correct} of ${report.golden.cases}; replay ${report.replay.candidate_correct} vs ${report.replay.incumbent_correct} of ${report.replay.cases}`
      : gain < need ? `golden ${report.golden.candidate_correct} vs ${report.golden.incumbent_correct} of ${report.golden.cases}: ${c.operator === 'update' ? 'a rewrite ' : ''}needs a gain of ${need}` : `replay fell from ${report.replay.incumbent_correct} to ${report.replay.candidate_correct} of ${report.replay.cases}`;
    store.decide(id, { promote, gate: report, critic_sha: cr.sha256 });
    return report;
  }

  /** After an advisory promotion: once the new version has its own forward record, compare it with its predecessor. */
  async function review({ artifact }) {
    const inc = store.incumbent(artifact), rec = await forwardRecord(artifact, traces.list(), forward), now_ = rec[inc.version] ?? { graded: 0, good: 0 }, prev = rec[inc.parent_version ?? 0] ?? { graded: 0, good: 0 };
    const rate = r => (r.graded ? Math.round(r.good / r.graded * 1000) / 1000 : null);
    const verdict = now_.graded < MIN_FORWARD_GRADED || prev.graded < MIN_FORWARD_GRADED ? 'too_early' : rate(now_) < rate(prev) ? 'roll_back_recommended' : 'holding';
    return { kind: 'policy_review', artifact, version: inc.version, forward: { current: { ...now_, rate: rate(now_) }, previous: { ...prev, rate: rate(prev) } }, verdict,
      note: verdict === 'roll_back_recommended' ? `version ${inc.version} grades worse forward than version ${inc.parent_version}; rollback_policy puts it back` : 'Advice is judged by forward grades only, once each version has its own.' };
  }

  /** One cycle: mine, propose for the artifacts with enough failures (routing fields; advice only with forward grades), gate each. */
  async function cycle({ artifacts, limit = 3, signal, onStep = () => {} } = {}) {
    const turns = traces.list(), packets = mine(turns).filter(p => !artifacts || artifacts.includes(p.artifact)), results = [];
    onStep(`mined ${turns.length} turns into ${packets.length} artifacts`);
    for (const p of packets.slice(0, limit)) {
      signal?.throwIfAborted();
      const fwd = (await forwardRecord(p.artifact, turns, forward))[store.incumbent(p.artifact).version];
      const proposal = await propose({ artifact: p.artifact, packet: p, advisory: (fwd?.graded ?? 0) >= MIN_FORWARD_GRADED });
      if (!proposal.candidate) { results.push(proposal); onStep(`${p.artifact}: ${proposal.skipped}`); continue; }
      onStep(`${p.artifact}: candidate v${proposal.candidate.version}, gating`);
      results.push({ artifact: p.artifact, candidate_version: proposal.candidate.version, gate: await gate({ id: proposal.candidate.id, signal }) });
    }
    return { kind: 'policy_cycle', turns: turns.length, artifacts: packets.length, results };
  }
  return { propose, gate, review, cycle };
}
