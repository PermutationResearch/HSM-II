// The learning layer over a research desk (2026-11-08): versioned policy, turn traces, the improvement loop, the
// critic pin and the judge's labeled decisions. It sits beside the harness, not inside it: core runs without it, and a
// host that wants the loop composes it with its desk. The host passes the turn's tool list (for routing replays), the
// desk's hypothesis grades and trigger records (forward evidence), its job runner, and a model call for the loop.
import { createPolicyStore } from './policy-store.mjs';
import { createPolicyLoop } from './policy-loop.mjs';
import { createTurnTraces } from './turn-traces.mjs';
import { codeVersion } from './code-version.mjs';
import { createCritic } from './critic.mjs';
import { createJudgeLog } from './judge-data.mjs';
import { createEpisodes, entitiesOfCalls, REFLECTION_PROMPT } from './episodes.mjs';
import {episodeContextMode} from './context-mode.mjs';
import { createDreaming } from './dream.mjs';
import { createDeskState } from './desk-state.mjs';
import { createFeedback } from './feedback.mjs';
import { createReports } from './report.mjs';
import { createProviders } from '../models/providers.mjs';
import { ROUTING_CASES, routeOnce } from '../eval/routing-eval.mjs';

// Memory guidance by model capability: strong models get a light touch (over-scripting what earns a note weakens them);
// weaker fallback models gain most from explicit steering. Evidence and safety rules are hard for every model.
const FALLBACK = new Set(['openai', 'ollama']);
export function memoryGuidance(provider) {
  if (!FALLBACK.has(provider)) return 'Memory: keep only what would vanish (stances, tested rules, plans); figures come from fresh reads.';
  return 'Memory guidance for this model (explicit): 1. Do not note prices, books or balances: fetch them again each time. 2. Note only what you derived and would lose otherwise: a tested rule (with how you know it is true), a plan, a trap. Use pin_evidence for a result to keep, idea_card for an idea with its evidence, freeze_hypothesis for a rule to test. 3. Call a rule confirmed only after it was graded (grade_hypothesis, trigger_reputation); until then say unconfirmed. 4. When the desk state lists a confirmed rule or a trap, follow it unless fresh evidence contradicts it, and say so if it does.';
}

/** Offered to a chat only on a desk whose host passes `operatorTools`. */
export const OPERATOR_TOOLS = new Set(['improve_policy', 'rollback_policy', 'run_policy_report', 'policy_report', 'dream_now']);

export function createLearning({ home, code = codeVersion(), tools = () => [], research = null, reputation = null, evidence = null, handoffs = null, jobs, loopModelCall = null, reportModelCall = null, reporter = 'reporting model', summaries = () => ({}), operatorTools = false, env = process.env, fetchImpl = fetch, now = () => Date.now() }) {
  const policy = createPolicyStore({ home, now }), traces = createTurnTraces({ home, now, code, evidence }), critic = createCritic({ home, now }), judgeLog = createJudgeLog({ home, now });
  // The inner loop first: per-asset episodes and the maintained desk state, read at the start of every turn.
  const episodes = createEpisodes({ home, now, prompt: () => policy.active().prompts.reflection?.text ?? REFLECTION_PROMPT }), deskState = createDeskState({ home, summaries, now });
  // Explicit feedback feeds the loop; reports run the held-out split under a separate configuration.
  const feedback = createFeedback({ home, traces, now }), reports = createReports({ home, store: policy, critic, judgeLog, feedback, now });
  const tracesWithFeedback = { list: (...a) => { const fb = feedback.forTraces(); return traces.list(...a).map(t => (fb.has(t.id) ? { ...t, feedback: fb.get(t.id) } : t)); } };

  /** What a turn starts from beyond its own conversation: the desk state, and the judged episodes of the assets it names. */
  async function contextFor({ question, threadId, judge, episodeMode = 'automatic' }) {
    episodeContextMode(episodeMode);
    const recall = episodeMode === 'lookup' ? {text:null,admitted:[],proposed:0} : await episodes.recallFor(question, { judge, threadId }).catch(() => ({ text: null, admitted: [], proposed: 0 }));
    return { text: [deskState.text(), recall.text].filter(Boolean).join('\n\n') || null, recall };
  }
  /** After a turn: its episodes (with a reflection) and the desk state. Never blocks or fails the turn. */
  async function afterTurn({ threadId, question, calls, outcome, answer, handles, modelCall, traceId = null }) {
    try { await episodes.record({ threadId, question, calls, outcome, answer, handles, modelCall }); } catch { /* the episode is lost, the turn is not */ }
    try { deskState.update({ question, outcome, entities: entitiesOfCalls(calls), handles, trace_id: traceId }); } catch { /* likewise */ }
  }
  const routeCase = (question, overlay) => routeOnce({ question, tools: tools().filter(t => !OWN.has(t.name)), modelCall: loopModelCall, policy: overlay });
  const loop = createPolicyLoop({ store: policy, critic, traces: tracesWithFeedback, modelCall: (input, options) => loopModelCall(input, options), routeCase, goldenCases: ROUTING_CASES, now,
    forward: { gradeHypothesis: async id => { const g = research ? await research.grade({ id }).catch(() => null) : null; return g?.status ? g : null; }, triggerRecord: name => reputation?.lookup(name) ?? null } });

  /** The recall judge's model call under the judge version in force: a local Ollama model once one is promoted. */
  const judgeModelCall = turnCall => { const j = policy.active().judge.recall; if (j?.provider !== 'ollama' || !j.model) return turnCall; const p = createProviders({ env: { ...env, RESEARCH_OLLAMA_MODEL: j.model }, fetchImpl }); return (input, options) => p.calls.ollama(input, options); };

  const own = [
    { name: 'improve_policy', description: 'Run one improvement cycle in the background: mine recorded turns for the map groups and playbooks with failing turns, propose a rewrite of their routing text, and promote it only if it beats the version in force on the golden suite and on replay of past turns. Advice changes only on forward grades. Only when the person asks to improve or retrain the desk.',
      inputSchema: { type: 'object', properties: { artifacts: { type: 'array', items: { type: 'string', maxLength: 80 }, maxItems: 5 }, limit: { type: 'integer', minimum: 1, maximum: 5 } }, additionalProperties: false },
      handler: ({ artifacts, limit = 2 } = {}) => {
        if (!loopModelCall) throw new Error('This desk has no model for the improvement loop');
        const check = critic.check();
        if (!check.ok) return { kind: 'policy_cycle', not_started: true, reason: check.reason };
        return { kind: 'job', job: jobs.start('policy', 'Policy improvement cycle', async ({ signal }) => loop.cycle({ artifacts, limit, signal })), note: 'job_status shows it; policy_versions shows what it proposed and each gate verdict.' };
      } },
    { name: 'policy_report', description: 'Show how the desk\'s routing has done as a trajectory: each held-out report (cases the loop never trains on, run by a separate reporting model) with the policy versions in force, regressions on cases solved before, and the human input the loop has used.',
      inputSchema: { type: 'object', properties: {}, additionalProperties: false }, annotations: { readOnlyHint: true }, handler: () => reports.trajectory() },
    { name: 'run_policy_report', description: 'Run the held-out routing report now in the background with the reporting model, under the policy in force. Only when the person asks for a report.',
      inputSchema: { type: 'object', properties: {}, additionalProperties: false },
      handler: () => { if (!reportModelCall) throw new Error('This desk has no reporting model'); if (String(reporter) === (env.RESEARCH_LOOP_PROVIDER || 'codex')) throw new Error(`The reporting model (${reporter}) is the loop's own provider; set RESEARCH_REPORT_PROVIDER to a different one, so the held-out report is not graded by the model that proposes policy`); return { kind: 'job', job: jobs.start('policy', 'Held-out policy report', async ({ signal }) => { const r = await reports.run({ cases: ROUTING_CASES, routeCase: (q, o) => routeOnce({ question: q, tools: tools().filter(t => !OWN.has(t.name)), modelCall: reportModelCall, policy: o }), reporter, signal }); return { correct: r.correct, cases: r.cases, failed_routes: r.errors, versions: r.versions }; }), note: 'policy_report shows it when done.' }; } },
    { name: 'policy_review', description: 'For a playbook whose advice was changed: compare the forward-graded record of the version in force with the one before it, and say whether to keep it or roll back.',
      inputSchema: { type: 'object', properties: { artifact: { type: 'string', maxLength: 80 } }, required: ['artifact'], additionalProperties: false }, annotations: { readOnlyHint: true }, handler: a => loop.review(a) },
    { name: 'judge_decisions', description: 'Show how many recall-judge decisions are logged and labeled by the owner, the latest ones, and how a labeled set exports for training a small local judge. Labels are added only by the owner in a terminal.',
      inputSchema: { type: 'object', properties: {}, additionalProperties: false }, annotations: { readOnlyHint: true },
      handler: () => ({ kind: 'judge_decisions', ...judgeLog.counts(), recent: judgeLog.list({ limit: 10 }).map(d => ({ id: d.id, at: d.at, question: d.question.slice(0, 160), admitted: d.admitted, candidates: d.candidates.length, label: d.label, judge: d.judge })), note: 'Label in a terminal: node web/research/learning/judge-data.mjs list, then label <id> correct|wrong [--admit=0,2]; export <file.jsonl> writes chat-format training data.' }) },
  ];
  // Dreaming: offline consolidation against ground truth, at most once a day while the workspace runs (dream.mjs).
  const dreaming = createDreaming({ home, episodes, traces: tracesWithFeedback, evidence, research, reputation, handoffs, deskState, loop, critic, policy, modelCall: loopModelCall, now });
  let dreamTimer = null;
  const startDreaming = ({ everyHours = 24, checkMs = 15 * 60_000 } = {}) => { if (dreamTimer) return; dreamTimer = setInterval(() => { const last = dreaming.lastAt(); if (!last || now() / 1000 - last >= everyHours * 3600) jobs.start('dream', 'Dreaming pass', async ({ signal }) => dreaming.dream({ signal })); }, checkMs); dreamTimer.unref?.(); };
  own.push(
    { name: 'dream_now', description: 'Run a dreaming pass now in the background: correct episodes against the turn records, turn graded results into confirmed rules and traps, demote stale or ungrounded entries, run the gated policy cycle, and revise the reflection instruction if its output keeps failing. Only when the person asks.',
      inputSchema: { type: 'object', properties: {}, additionalProperties: false }, handler: () => ({ kind: 'job', job: jobs.start('dream', 'Dreaming pass', async ({ signal }) => dreaming.dream({ signal })), note: 'dream_log shows it when done.' }) },
    { name: 'dream_log', description: 'Show recent dreaming passes (what was corrected, derived, demoted, improved or revised) and the desk state\'s confirmed and unconfirmed entries with their evidence.',
      inputSchema: { type: 'object', properties: {}, additionalProperties: false }, annotations: { readOnlyHint: true }, handler: () => ({ kind: 'dream_log', passes: dreaming.log().slice(-5), entries: deskState.entries(), archived: deskState.archive().length }) });
  // The tools that run the loop, change the policy in force or read the held-out report reach a chat only where the
  // host passes operatorTools (2026-11-18): a chat that reads untrusted data should not hold them, and a held-out
  // result in a turn's tool results reaches the traces the proposer mines. Reading versions and the dream log stays.
  const everything = (context = {}) => [...policy.tools(), ...own, ...episodes.tools(context)];
  const all = (context = {}) => everything(context).filter(t => operatorTools || !OPERATOR_TOOLS.has(t.name));
  const OWN = new Set(everything().map(t => t.name));
  return { policy, traces, critic, judgeLog, loop, judgeModelCall, episodes, deskState, feedback, reports, dreaming, startDreaming, memoryGuidance, contextFor, afterTurn, tools: all, close: () => { clearInterval(dreamTimer); policy.close(); traces.close(); judgeLog.close(); episodes.close(); feedback.close(); reports.close(); } };
}
