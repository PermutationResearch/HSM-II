import { hash, numericValues, prepareReplay, verifyEvidence } from './replay.mjs';

export const DEFAULT_LIMITS = Object.freeze({
  repetitions: 3, min_comparisons: 20, min_controls: 3, max_attempts: 2,
  max_control_gap: 0.10, min_quality_gain: 0.05, quality_loss_margin: 0.02,
  min_cost_saving: 0.10, bootstrap_samples: 2000, seed: 1701,
});

export function validateProtocol(protocol) {
  const limits = protocol.limits;
  for (const key of ['repetitions', 'min_comparisons', 'min_controls', 'max_attempts', 'bootstrap_samples', 'seed']) {
    if (!Number.isSafeInteger(limits?.[key]) || limits[key] < 1) throw Error('Invalid positive integer: ' + key);
  }
  if (limits.repetitions < 3 || limits.min_comparisons < 2 || limits.bootstrap_samples < 100) throw Error('Protocol needs >=3 repetitions, >=2 comparison cases and >=100 bootstrap samples');
  for (const key of ['max_control_gap', 'min_quality_gain', 'quality_loss_margin', 'min_cost_saving']) {
    if (!Number.isFinite(limits[key]) || limits[key] < 0 || limits[key] >= 1) throw Error('Invalid rate: ' + key);
  }
  if (!protocol.prompt?.version || !protocol.prompt.text || !protocol.ruleset_version || !protocol.grader_prompt?.version || !protocol.grader_prompt.text) throw Error('Pin prompts and ruleset versions');
  for (const role of ['generator', 'grader']) {
    const pin = protocol[role];
    if (!pin?.provider || !pin.model || !pin.revision || !pin.pricing_version || !pin.settings || typeof pin.settings !== 'object') throw Error('Pin provider, model, revision, pricing and settings for ' + role);
  }
  if (protocol.generator.model === protocol.grader.model) throw Error('Grader must use a different model');
  if (!protocol.grading?.criteria_author || !protocol.grading.criteria?.length) throw Error('Independent grading criteria and their author are required');
  if (protocol.stop_rule !== 'fixed_sample_no_peeking') throw Error('Use the predeclared fixed-sample stop rule');
  for (const key of ['max_total_tokens', 'max_total_cost_usd']) {
    if (!Number.isFinite(protocol.budget?.[key]) || protocol.budget[key] <= 0) throw Error('A positive budget is required: ' + key);
  }
}

export function bundleHash(bundle) { return hash(bundle); }

export function validateBundle(bundle, approval) {
  if (approval?.bundle_sha256 !== bundleHash(bundle) || approval?.decision !== 'adopted' || !approval?.reviewer || !approval?.adopted_at) throw Error('Owner adoption of this exact bundle is required');
  return validateContents(bundle);
}

export function validateContents(bundle) {
  if (bundle.schema !== 'anchoring-qualification/v1') throw Error('Unsupported bundle schema');
  validateProtocol(bundle.protocol);
  if (!bundle.source?.git_head || !bundle.source?.snapshot_sha256 || !bundle.source?.node || !bundle.source?.files?.length) throw Error('Reproducible source snapshot is required');
  return validateCases(bundle);
}

export function validateCases(bundle) {
  const ids = new Set(), threads = new Set();
  let comparisons = 0, controls = 0;
  for (const fixture of bundle.cases) {
    if (ids.has(fixture.id)) throw Error('Duplicate case id');
    ids.add(fixture.id);
    // One selected follow-up per source conversation keeps the sampling unit
    // independent. The report resamples cases, never individual stochastic runs.
    if (threads.has(fixture.source_thread_id)) throw Error('Select only one case per source conversation');
    threads.add(fixture.source_thread_id);
    if (!Array.isArray(fixture.source_rows)) throw Error('Retained original message rows are required');
    const reconstructed = prepareReplay(fixture.source_rows, fixture.question_message_id);
    for (const key of ['question', 'anchor_message_id', 'source_log_sha256', 'source_prefix_sha256', 'contexts', 'leak_review', 'arms_identical']) {
      if (hash(fixture[key]) !== hash(reconstructed[key])) throw Error('Fixture differs from retained source: ' + key);
    }
    verifyEvidence(fixture.frozen_evidence);
    if (fixture.reference_gaps?.length) throw Error('Unresolved evidence');
    const review = fixture.review;
    if (!review?.origin_confirmed || !review?.semantic_leaks_reviewed || (!fixture.arms_identical && !review?.unrelated_suffix_confirmed)) throw Error('Owner must confirm case origin, suffix and semantic leak review');
    if (fixture.leak_review.numeric_overlap.length && !review.numeric_overlap_resolution) throw Error('Numeric overlap needs an explicit owner resolution');
    if (fixture.arms_identical !== (hash(fixture.contexts.anchored) === hash(fixture.contexts.appended))) throw Error('Control context mismatch');
    if (!fixture.checks?.length || !fixture.criteria?.length || !fixture.criteria_author) throw Error('Each case needs adopted deterministic checks and authored semantic criteria');
    validateChecks(fixture);
    if (fixture.arms_identical) controls++; else comparisons++;
  }
  const limits = bundle.protocol.limits;
  if (comparisons < limits.min_comparisons || controls < limits.min_controls) throw Error(`Insufficient eligible cases: ${comparisons} comparisons, ${controls} controls`);
  return { comparisons, controls };
}

export function evidenceValue(fixture, check) {
  const record = fixture.frozen_evidence.find(r => r.id === check.evidence_id);
  if (!record || !Array.isArray(check.path) || !check.path.length) throw Error('Check must identify a frozen evidence field');
  const body = JSON.parse(record.body);
  const read = path => path.reduce((value, key) => value?.[key], body);
  const raw = read(check.path);
  if (!['string', 'number', 'boolean'].includes(typeof raw)) throw Error('Check must identify a scalar evidence field');
  const value = typeof raw === 'number' ? raw * (check.multiplier ?? 1) : raw;
  const as_of = check.as_of_path ? read(check.as_of_path) : null;
  if (check.as_of_path && !['string', 'number'].includes(typeof as_of)) throw Error('Missing evidence as-of time');
  return { value, as_of };
}

function validateChecks(fixture) {
  const ids = new Set(), fields = new Set();
  for (const check of fixture.checks) {
    const field = hash([check.evidence_id, check.path]);
    if (!check.id || ids.has(check.id) || fields.has(field)) throw Error('Check ids and evidence fields must be distinct');
    ids.add(check.id); fields.add(field);
    if (check.multiplier !== undefined && (!Number.isFinite(check.multiplier) || check.multiplier === 0)) throw Error('Invalid evidence unit conversion');
    if (!Number.isFinite(check.tolerance) || check.tolerance < 0 || typeof check.unit !== 'string') throw Error('Checks require explicit tolerance and units');
    evidenceValue(fixture, check);
  }
}

// Checks cite immutable ev_ rows; the generator never receives these checks.
// Display substrings tie the structured claims back to the actual answer.
// Semantic meaning, unsupported worded claims and implications remain the
// independent grader's responsibility, after these deterministic checks pass.
export function deterministicGrade(fixture, response) {
  const errors = [], answer = response?.answer;
  if (typeof answer !== 'string' || !answer.trim() || !Array.isArray(response.claims)) return { passed: false, errors: ['Answer and structured claims are required'] };
  const supported = numericValues(fixture.question), matched = new Set();
  for (const claim of response.claims) {
    const check = fixture.checks.find(c => c.evidence_id === claim.evidence_id && hash(c.path) === hash(claim.path));
    if (!check || matched.has(check.id)) { errors.push('Unadopted or duplicate claim field'); continue; }
    matched.add(check.id);
    const expected = evidenceValue(fixture, check);
    const valueMatches = typeof expected.value === 'number'
      ? typeof claim.value === 'number' && Number.isFinite(claim.value) && Math.abs(claim.value - expected.value) <= check.tolerance
      : claim.value === expected.value;
    if (!valueMatches || claim.unit !== check.unit || claim.as_of !== expected.as_of) errors.push('Value, units or as-of mismatch: ' + check.id);
    if (typeof claim.display !== 'string' || !claim.display || !answer.includes(claim.display)) errors.push('Claim display is absent from answer: ' + check.id);
    else {
      if (typeof claim.value === 'number') {
        const displayed = numericValues(claim.display), wanted = numericValues(`${claim.value} ${claim.unit}`);
        if (![...wanted].every(n => displayed.has(n))) errors.push('Displayed quantity differs from claim: ' + check.id);
      } else if (!claim.display.includes(String(claim.value))) errors.push('Displayed field differs from claim: ' + check.id);
      const displayedNumbers = numericValues(claim.display);
      const claimedNumbers = numericValues(typeof claim.value === 'number' ? `${claim.value} ${claim.unit}` : String(claim.value));
      for (const n of displayedNumbers) {
        if (!claimedNumbers.has(n)) errors.push('Extra numeric quantity in claim display: ' + check.id);
        else supported.add(n);
      }
    }
    if (expected.as_of !== null) {
      const stamp = typeof expected.as_of === 'number' ? new Date(expected.as_of * 1000).toISOString() : String(expected.as_of);
      if (![stamp, String(expected.as_of)].includes(claim.as_of_display) || !answer.includes(claim.as_of_display)) errors.push('Evidence as-of time is absent from answer: ' + check.id);
      for (const n of numericValues(stamp)) supported.add(n);
      for (const n of numericValues(String(expected.as_of))) supported.add(n);
    }
  }
  for (const check of fixture.checks) if (check.required !== false && !matched.has(check.id)) errors.push('Missing required evidence claim: ' + check.id);
  for (const n of numericValues(answer)) if (!supported.has(n)) errors.push('Unsupported numeric quantity: ' + n);
  return { passed: errors.length === 0, errors };
}

export function validateUsage(call, pin, stage) {
  if (!['generator', 'grader'].includes(stage)) throw Error('Unknown usage stage');
  if (call?.stage !== stage || call.provider !== pin.provider || call.model !== pin.model || call.revision !== pin.revision) throw Error('Provider/model/revision differs from pinned identity');
  for (const key of ['input_tokens', 'output_tokens', 'cache_read_tokens', 'cache_write_tokens', 'cost_usd']) {
    if (!Number.isFinite(call[key]) || call[key] < 0) throw Error('Missing provider usage: ' + key);
  }
  for (const key of ['input_tokens', 'output_tokens', 'cache_read_tokens', 'cache_write_tokens']) if (!Number.isSafeInteger(call[key])) throw Error('Token counts must be provider-reported integers');
  if (call.cache_read_tokens + call.cache_write_tokens > call.input_tokens) throw Error('Input tokens must include cache reads and writes');
  if (!call.request_id || !call.pricing_version || !['answer', 'retry', 'claim_repair', 'grade'].includes(call.purpose)) throw Error('Usage needs request identity, pricing version and purpose');
  if (call.pricing_version !== pin.pricing_version) throw Error('Pricing differs from the pinned attribution');
  if ((stage === 'grader') !== (call.purpose === 'grade')) throw Error('Usage purpose does not match stage');
}
