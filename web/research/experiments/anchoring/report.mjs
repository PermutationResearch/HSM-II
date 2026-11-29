import { hash } from './replay.mjs';
import { validateBundle, validateUsage, deterministicGrade } from './protocol.mjs';
import { random, schedule } from './runner.mjs';

const mean = numbers => numbers.length ? numbers.reduce((a, b) => a + b, 0) / numbers.length : null;
const quantile = (numbers, p) => [...numbers].sort((a, b) => a - b)[Math.min(numbers.length - 1, Math.floor(p * numbers.length))];
const callsOf = row => [...row.attempts.flatMap(a => a.calls), ...(row.grading?.calls ?? [])];
// A local JSON approval is an intent record, not a protected authorization.
// This reporting path has no authority to promote any result into evidence.
function unenforcedReport(diagnostic) {
  return {
    ...diagnostic,
    status: 'unenforced', diagnostic_status: diagnostic.status,
    adoption: 'not_adopted', enforcement: 'unenforced', approval_status: 'recorded_unprotected',
    evidence_eligibility: { adopted_evidence: false, product_cases: false, reporting: false },
  };
}
function totals(rows) {
  const calls = rows.flatMap(callsOf), generator = calls.filter(c => c.stage === 'generator');
  const sum = (source, field) => source.reduce((n, c) => n + c[field], 0);
  const correct = rows.filter(r => r.correct).length;
  const tokens = sum(calls, 'input_tokens') + sum(calls, 'output_tokens');
  const answerTokens = sum(generator, 'input_tokens') + sum(generator, 'output_tokens');
  return {
    attempts: rows.length, correct, pass_rate: rows.length ? correct / rows.length : null,
    all_repetitions_pass_rate: mean([...new Set(rows.map(r => r.case_id))].map(id => Number(rows.filter(r => r.case_id === id).every(r => r.correct)))),
    tokens, generator_tokens: answerTokens, cache_read_tokens: sum(calls, 'cache_read_tokens'), cache_write_tokens: sum(calls, 'cache_write_tokens'),
    cost_usd: sum(calls, 'cost_usd'), generator_cost_usd: sum(generator, 'cost_usd'),
    tokens_per_correct: correct ? tokens / correct : null, cost_per_correct_usd: correct ? sum(calls, 'cost_usd') / correct : null,
    generator_tokens_per_correct: correct ? answerTokens / correct : null,
    generator_cost_per_correct_usd: correct ? sum(generator, 'cost_usd') / correct : null,
    provider_calls: calls.length, retry_calls: calls.filter(c => c.purpose === 'retry').length,
    claim_repair_calls: calls.filter(c => c.purpose === 'claim_repair').length,
  };
}
function difference(groups) {
  return mean(groups.map(rows => mean(rows.filter(r => r.arm === 'anchored').map(r => Number(r.correct))) - mean(rows.filter(r => r.arm === 'appended').map(r => Number(r.correct)))));
}
function savings(groups) {
  const rows = groups.flat(), a = totals(rows.filter(r => r.arm === 'anchored')), b = totals(rows.filter(r => r.arm === 'appended'));
  return a.cost_per_correct_usd !== null && b.cost_per_correct_usd > 0 ? 1 - a.cost_per_correct_usd / b.cost_per_correct_usd : null;
}

/** Fixed-sample exploratory intervals. Cases (one per conversation), not
 * repeated calls, are the resampling units. This is never automatic promotion. */
export function qualificationReport(bundle, approval, results) {
  validateBundle(bundle, approval);
  const reasons = [], expected = schedule(bundle), seenRequests = new Set(), seenContexts = new Set();
  if (results.bundle_sha256 !== hash(bundle)) throw Error('Results do not match the adopted bundle');
  if (!results.complete || results.stop_reason || results.rows.length !== expected.length) reasons.push('Incomplete fixed sample');
  for (let i = 0; i < results.rows.length; i++) {
    const row = results.rows[i], scheduled = expected[i];
    if (!scheduled || hash([row.case_id, row.arm, row.repetition]) !== hash([scheduled.case_id, scheduled.arm, scheduled.repetition]) || row.bundle_sha256 !== hash(bundle)) throw Error('Missing, duplicate or reordered run records');
    if (!row.attempts?.length || row.attempts.length > bundle.protocol.limits.max_attempts) throw Error('Invalid attempt count');
    const fixture = bundle.cases.find(c => c.id === row.case_id);
    for (const attempt of row.attempts) {
      if (!attempt.error && hash(deterministicGrade(fixture, attempt.response)) !== hash(attempt.deterministic)) throw Error('Deterministic grade differs from frozen evidence');
    }
    if (row.correct !== (row.status === 'graded' && row.grading?.response?.passed === true && row.attempts.at(-1).deterministic?.passed === true)) throw Error('Correctness record is inconsistent');
    if (row.status === 'grading_error') reasons.push('Independent grader failed');
    for (const attempt of [...row.attempts, ...(row.grading ? [row.grading] : [])]) if (!attempt.calls?.length) reasons.push('Missing usage');
    for (const call of callsOf(row)) {
      validateUsage(call, call.stage === 'grader' ? bundle.protocol.grader : bundle.protocol.generator, call.stage);
      if (!call.context_id || seenRequests.has(call.request_id) || seenContexts.has(call.context_id)) throw Error('Usage is duplicated or contexts were reused');
      seenRequests.add(call.request_id); seenContexts.add(call.context_id);
    }
  }
  const groups = type => bundle.cases.filter(c => c.arms_identical === type).map(c => results.rows.filter(r => r.case_id === c.id));
  const comparisons = groups(false), controls = groups(true);
  const arms = Object.fromEntries(['anchored', 'appended'].map(arm => [arm, totals(results.rows.filter(r => r.arm === arm))]));
  if (reasons.length) return unenforcedReport({ status: 'inconclusive', reasons: [...new Set(reasons)], arms });
  const rand = random(bundle.protocol.limits.seed), draw = groups => Array.from({ length: groups.length }, () => groups[Math.floor(rand() * groups.length)]);
  const effect = [], noise = [], adjusted = [], saving = [];
  for (let i = 0; i < bundle.protocol.limits.bootstrap_samples; i++) {
    const sample = draw(comparisons), control = draw(controls), d = difference(sample), n = difference(control);
    effect.push(d); noise.push(n); adjusted.push(d - n);
    const s = savings(sample); if (s !== null) saving.push(s);
  }
  const interval = values => ({ low: quantile(values, 0.025), high: quantile(values, 0.975) });
  const quality_ci = interval(effect), adjusted_ci = interval(adjusted), control_ci = interval(noise);
  const noise_floor = quantile(noise.map(Math.abs), 0.95), limits = bundle.protocol.limits;
  const cost_ci = saving.length === limits.bootstrap_samples ? interval(saving) : null;
  const control_gap = difference(controls), quality_gain = difference(comparisons);
  if (Math.abs(control_gap) > limits.max_control_gap) reasons.push('Control imbalance exceeds the predeclared limit');
  const qualityWin = !reasons.length && quality_ci.low > Math.max(limits.min_quality_gain, noise_floor) && adjusted_ci.low > limits.min_quality_gain;
  const costWin = !reasons.length && quality_ci.low >= -limits.quality_loss_margin && adjusted_ci.low >= -limits.quality_loss_margin && cost_ci?.low >= limits.min_cost_saving;
  return unenforcedReport({
    status: reasons.length ? 'inconclusive' : qualityWin ? 'quality_win_candidate' : costWin ? 'cost_win_candidate' : 'no_demonstrated_win',
    reasons, adoption: 'not_adopted', comparisons: comparisons.length, controls: controls.length,
    repetitions: limits.repetitions, arms,
    comparison_arms: Object.fromEntries(['anchored', 'appended'].map(arm => [arm, totals(comparisons.flat().filter(r => r.arm === arm))])),
    quality: { gain: quality_gain, interval_95: quality_ci, control_adjusted_interval_95: adjusted_ci },
    control: { gap: control_gap, interval_95: control_ci, absolute_noise_floor_95: noise_floor },
    cost: { saving_per_correct: savings(comparisons), interval_95: cost_ci },
    method: 'Seeded paired case-cluster bootstrap; fixed sample; exploratory intervals, not a power guarantee. Local adoption is recorded but unprotected; this diagnostic is ineligible as adopted evidence, product cases, or reporting evidence.',
  });
}
