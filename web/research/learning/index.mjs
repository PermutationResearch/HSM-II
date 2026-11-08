// The learning layer over a research desk (2026-11-08): versioned policy, turn traces, the improvement loop, the
// critic pin and the judge's labeled decisions. It sits beside the harness, not inside it: core runs without it, and a
// host that wants the loop composes it with its desk. The host passes the turn's tool list (for routing replays), the
// desk's hypothesis grades and trigger records (forward evidence), its job runner, and a model call for the loop.
import { createPolicyStore } from './policy-store.mjs';
import { createPolicyLoop } from './policy-loop.mjs';
import { createTurnTraces } from './turn-traces.mjs';
import { createCritic } from './critic.mjs';
import { createJudgeLog } from './judge-data.mjs';
import { createEpisodes, entitiesOfCalls } from './episodes.mjs';
import { createDeskState } from './desk-state.mjs';
import { createFeedback } from './feedback.mjs';
import { createReports } from './report.mjs';
import { createProviders } from '../core/providers.mjs';
import { ROUTING_CASES, routeOnce } from '../eval/routing-eval.mjs';

export function createLearning({ home, tools = () => [], research = null, reputation = null, jobs, loopModelCall = null, reportModelCall = null, reporter = 'reporting model', summaries = () => ({}), env = process.env, fetchImpl = fetch, now = () => Date.now() }) {
  const policy = createPolicyStore({ home, now }), traces = createTurnTraces({ home, now }), critic = createCritic({ home, now }), judgeLog = createJudgeLog({ home, now });
  // The inner loop first: per-asset episodes and the maintained desk state, read at the start of every turn.
  const episodes = createEpisodes({ home, now }), deskState = createDeskState({ home, summaries, now });
  // Explicit feedback feeds the loop; reports run the held-out split under a separate configuration.
  const feedback = createFeedback({ home, traces, now }), reports = createReports({ home, store: policy, critic, judgeLog, feedback, now });
  const tracesWithFeedback = { list: (...a) => { const fb = feedback.forTraces(); return traces.list(...a).map(t => (fb.has(t.id) ? { ...t, feedback: fb.get(t.id) } : t)); } };

  /** What a turn starts from beyond its own conversation: the desk state, and the judged episodes of the assets it names. */
  async function contextFor({ question, threadId, judge }) {
    const recall = await episodes.recallFor(question, { judge, threadId }).catch(() => ({ text: null, admitted: [], proposed: 0 }));
    return { text: [deskState.text(), recall.text].filter(Boolean).join('\n\n') || null, recall };
  }
  /** After a turn: its episodes (with a reflection) and the desk state. Never blocks or fails the turn. */
  async function afterTurn({ threadId, question, calls, outcome, answer, handles, modelCall }) {
    try { await episodes.record({ threadId, question, calls, outcome, answer, handles, modelCall }); } catch { /* the episode is lost, the turn is not */ }
    try { deskState.update({ question, outcome, entities: entitiesOfCalls(calls), handles }); } catch { /* likewise */ }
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
      handler: () => { if (!reportModelCall) throw new Error('This desk has no reporting model'); return { kind: 'job', job: jobs.start('policy', 'Held-out policy report', async ({ signal }) => { const r = await reports.run({ cases: ROUTING_CASES, routeCase: (q, o) => routeOnce({ question: q, tools: tools().filter(t => !OWN.has(t.name)), modelCall: reportModelCall, policy: o }), reporter, signal }); return { correct: r.correct, cases: r.cases, failed_routes: r.errors, versions: r.versions }; }), note: 'policy_report shows it when done.' }; } },
    { name: 'policy_review', description: 'For a playbook whose advice was changed: compare the forward-graded record of the version in force with the one before it, and say whether to keep it or roll back.',
      inputSchema: { type: 'object', properties: { artifact: { type: 'string', maxLength: 80 } }, required: ['artifact'], additionalProperties: false }, annotations: { readOnlyHint: true }, handler: a => loop.review(a) },
    { name: 'judge_decisions', description: 'Show how many recall-judge decisions are logged and labeled by the owner, the latest ones, and how a labeled set exports for training a small local judge. Labels are added only by the owner in a terminal.',
      inputSchema: { type: 'object', properties: {}, additionalProperties: false }, annotations: { readOnlyHint: true },
      handler: () => ({ kind: 'judge_decisions', ...judgeLog.counts(), recent: judgeLog.list({ limit: 10 }).map(d => ({ id: d.id, at: d.at, question: d.question.slice(0, 160), admitted: d.admitted, candidates: d.candidates.length, label: d.label, judge: d.judge })), note: 'Label in a terminal: node web/research/learning/judge-data.mjs list, then label <id> correct|wrong [--admit=0,2]; export <file.jsonl> writes chat-format training data.' }) },
  ];
  const all = () => [...policy.tools(), ...own, ...episodes.tools()];
  const OWN = new Set(all().map(t => t.name));
  return { policy, traces, critic, judgeLog, loop, judgeModelCall, episodes, deskState, feedback, reports, contextFor, afterTurn, tools: all, close: () => { policy.close(); traces.close(); judgeLog.close(); episodes.close(); feedback.close(); reports.close(); } };
}
