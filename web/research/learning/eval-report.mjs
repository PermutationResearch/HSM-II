// Reading routing-eval runs honestly (owner, 2026-11-10). The scorer in eval/ is the critic and stays as written; this
// module only reads its rows. A row whose route failed (provider down, out of quota, CLI error) measured the provider,
// not the harness, so it is void: counted apart, never a miss. Repeats report their range and the cases that flipped,
// and two arms are compared only when everything but the code under test matches (the envelope); a gap no wider than
// the arms' own run-to-run range is "within noise".
import { createHash } from 'node:crypto';

const sha = value => createHash('sha256').update(JSON.stringify(value)).digest('hex');
const round = x => Math.round(x * 1000) / 1000;

/** A hash of the case set, so a figure names the questions it was scored on. */
export const caseSetSha256 = cases => sha(cases.map(k => ({ id: k.id, question: k.question, groups: [...k.groups], tools: [...k.tools], expect_no_tool: !!k.expect_no_tool, forbidden_tools: [...(k.forbidden_tools || [])] })));

/** One run's score over the rows that routed: void rows (an error) are listed, not counted as wrong. */
export function answeredScore(report) {
  const rows = report.rows || [], voided = rows.filter(r => r.error), live = rows.filter(r => !r.error);
  const share = key => (live.length ? round(live.filter(r => r[key]).length / live.length) : null);
  const input = live.reduce((t, r) => t + (Number.isFinite(r.tokens?.input) ? r.tokens.input : 0), 0), correct = live.filter(r => r.tool_ok).length;
  return { cases: rows.length, routed: live.length, void: voided.length, void_cases: voided.map(r => r.id), tool_accuracy: share('tool_ok'), group_accuracy: share('group_ok'), correct, input_per_correct_tool: correct && live.some(r => Number.isFinite(r.tokens?.input)) ? Math.round(input / correct) : null };
}

/** Repeats of one arm: each run's answered score, the range of each figure, and the cases whose verdict differed. */
export function summarizeRuns(runs) {
  const scores = runs.map(answeredScore), range = values => { const v = values.filter(Number.isFinite); return v.length ? { values, min: Math.min(...v), max: Math.max(...v) } : { values, min: null, max: null }; };
  const verdicts = new Map();
  for (const run of runs) for (const r of run.rows || []) if (!r.error) verdicts.set(r.id, [...(verdicts.get(r.id) || []), r.tool_ok]);
  const flipped = [...verdicts.entries()].filter(([, v]) => new Set(v).size > 1).map(([id, v]) => ({ id, passed: v.filter(Boolean).length, of: v.length }));
  return {
    runs: runs.length,
    tool_accuracy: range(scores.map(s => s.tool_accuracy)),
    group_accuracy: range(scores.map(s => s.group_accuracy)),
    input_tokens: range(runs.map(r => r.tokens?.input ?? null)),
    cached_tokens: range(runs.map(r => r.tokens?.cached ?? null)),
    cache_write_tokens: range(runs.map(r => r.tokens?.cache_write ?? null)),
    input_per_correct_tool: range(scores.map(s => s.input_per_correct_tool)),
    wall_ms: range(runs.map(r => r.wall_ms ?? null)),
    void: scores.map(s => s.void),
    flipped,
  };
}

// Fields two arms must share to be compared: everything that is not the code under test.
const ENVELOPE_KEYS = ['provider', 'models', 'efforts', 'cli_version', 'concurrency', 'case_set_sha256', 'critic_sha256'];

/** Which envelope fields differ between two reports (empty means the arms differ only in their code). */
export function envelopeDifferences(a, b) {
  return ENVELOPE_KEYS.filter(k => JSON.stringify(a.envelope?.[k] ?? null) !== JSON.stringify(b.envelope?.[k] ?? null));
}

/** Compare two arms. A gap within either arm's own range of repeats is within noise; fewer than 3 runs per arm is no verdict. */
export function compareArms(a, b, { minRuns = 3 } = {}) {
  const differs = envelopeDifferences(a, b);
  if (differs.length) return { comparable: false, differs, verdict: `not comparable: ${differs.join(', ')} differ` };
  const sa = a.repeats, sb = b.repeats, runs = Math.min(sa?.runs ?? 0, sb?.runs ?? 0);
  const side = key => {
    const [x, y] = [sa?.[key], sb?.[key]];
    if (!x || !y || x.min == null || y.min == null) return null;
    const separated = x.max < y.min || y.max < x.min;
    return { a: [x.min, x.max], b: [y.min, y.max], separated };
  };
  const accuracy = side('tool_accuracy'), cost = side('input_per_correct_tool');
  const verdict = runs < minRuns ? `no verdict: ${runs} run(s) per arm, need ${minRuns}`
    : `accuracy ${accuracy?.separated ? 'differs beyond run-to-run range' : 'within noise'}; input per correct ${cost?.separated ? 'differs beyond run-to-run range' : 'within noise'}`;
  return { comparable: true, runs, code: { a: a.code?.tree_sha256 ?? null, b: b.code?.tree_sha256 ?? null }, accuracy, cost, verdict };
}
