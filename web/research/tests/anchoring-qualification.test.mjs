import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, readFileSync, statSync, writeFileSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { hash, prepareReplay, freezeEvidence, numericValues, answerInput } from '../experiments/anchoring/replay.mjs';
import { DEFAULT_LIMITS, validateBundle, deterministicGrade } from '../experiments/anchoring/protocol.mjs';
import { runQualification, schedule } from '../experiments/anchoring/runner.mjs';
import { qualificationReport } from '../experiments/anchoring/report.mjs';
import { inventory, writePrivate, captureSource, verifySource } from '../experiments/anchoring/workspace.mjs';
import { main } from '../experiments/anchoring/cli.mjs';
import { createAdapter } from '../experiments/anchoring/command-adapter.mjs';

const observed = 1794440000, timestamp = new Date(observed * 1000).toISOString();
const body = JSON.stringify({ asset: 'BTC', win_rate: 0.25, observed_at: observed });
const evidence = { tool: 'series_backtest', args: '{}', body };
evidence.sha256 = hash(evidence.tool + '\n' + evidence.args + '\n' + body);
evidence.id = 'ev_' + evidence.sha256.slice(0, 16);
function sourceRows(control = false) {
  const rows = [
    { i: 0, kind: 'user', text: 'Show the backtest' },
    { i: 1, kind: 'tool', text: JSON.stringify({ name: evidence.tool, payload: JSON.parse(body) }) },
    { i: 2, kind: 'talk', text: 'Here is the historical backtest.' },
    { i: 3, kind: 'user', text: 'Is that repeatable?' },
    { i: 4, kind: 'talk', text: 'EXCLUDED_ORIGINAL_ANSWER: this is the old reply.' },
    { i: 5, kind: 'user', text: 'Switch to a different topic.' },
    { i: 6, kind: 'talk', text: 'The later topic has no market figures.' },
  ];
  return control ? rows.slice(0, 5) : rows;
}
function fixture(id, control = false) {
  const rows = sourceRows(control), replay = prepareReplay(rows, 3);
  return {
    ...replay, id, source_thread_id: 'thread-' + id, source_rows: rows,
    frozen_evidence: [evidence], reference_gaps: [],
    review: { origin_confirmed: true, semantic_leaks_reviewed: true, unrelated_suffix_confirmed: true },
    checks: [
      { id: 'asset', evidence_id: evidence.id, path: ['asset'], unit: '', tolerance: 0 },
      { id: 'rate', evidence_id: evidence.id, path: ['win_rate'], multiplier: 100, unit: 'percent', tolerance: 0, as_of_path: ['observed_at'] },
    ],
    criteria_author: 'test-owner', criteria: ['Keep the observation historical and do not promise a future edge.'],
  };
}
function bundle() {
  return {
    schema: 'anchoring-qualification/v1',
    protocol: {
      limits: { ...DEFAULT_LIMITS, min_comparisons: 2, min_controls: 2, bootstrap_samples: 200 },
      stop_rule: 'fixed_sample_no_peeking', budget: { max_total_tokens: 100_000, max_total_cost_usd: 100 },
      generator: { provider: 'test', model: 'answer-model', revision: 'frozen-1', pricing_version: 'test-pricing-v1', settings: { temperature: 0.5 } },
      grader: { provider: 'test', model: 'judge-model', revision: 'frozen-2', pricing_version: 'test-pricing-v1', settings: { temperature: 0 } },
      prompt: { version: 'p1', text: 'Answer from frozen evidence.' }, grader_prompt: { version: 'g1', text: 'Grade independently.' },
      ruleset_version: 'r1', grading: { criteria_author: 'test-owner', criteria: ['No unsupported claims.'] },
    },
    source: { git_head: 'test-commit', snapshot_sha256: 'test-snapshot', files: [{ path: 'test.mjs', sha256: 'test' }], node: process.version },
    cases: [fixture('a'), fixture('b'), fixture('c', true), fixture('d', true)],
  };
}
const approve = b => ({ decision: 'adopted', bundle_sha256: hash(b), reviewer: 'test-owner', adopted_at: '2026-11-17T00:00:00Z' });
function response(value = 25) {
  return {
    answer: `BTC won ${value} percent as of ${timestamp}. This is historical evidence.`,
    claims: [
      { evidence_id: evidence.id, path: ['asset'], value: 'BTC', unit: '', as_of: null, display: 'BTC' },
      { evidence_id: evidence.id, path: ['win_rate'], value, unit: 'percent', as_of: observed, as_of_display: timestamp, display: `${value} percent` },
    ],
  };
}
function meteredAdapter(b, { generate = () => response(), grade = () => ({ passed: true, rationale: 'Supported, historical and appropriately limited.' }) } = {}) {
  let serial = 0;
  const inputs = [], usage = (stage, pin, purpose, count) => ({
    stage, provider: pin.provider, model: pin.model, revision: pin.revision,
    purpose, request_id: 'request-' + ++serial, context_id: 'context-' + serial,
    input_tokens: count, output_tokens: 10, cache_read_tokens: 5, cache_write_tokens: 0,
    cost_usd: count / 100_000, pricing_version: 'test-pricing-v1',
  });
  return {
    identity: { generator: b.protocol.generator, grader: b.protocol.grader }, inputs,
    async generate(input, { pin, onUsage, purpose }) {
      inputs.push({ stage: 'generator', input });
      onUsage(usage('generator', pin, purpose, input.history.length * 100));
      return generate(input);
    },
    async grade(input, { pin, onUsage }) {
      inputs.push({ stage: 'grader', input }); onUsage(usage('grader', pin, 'grade', 20)); return grade(input);
    },
  };
}

test('historical replay excludes the original answer and preserves actual later order', () => {
  const rows = sourceRows(), before = structuredClone(rows), replay = prepareReplay(rows, 3);
  assert.deepEqual(rows, before);
  assert.deepEqual(replay.contexts.anchored.map(r => r.source_message_id), [0, 1, 2]);
  assert.deepEqual(replay.contexts.appended.map(r => r.source_message_id), [0, 1, 2, 5, 6]);
  assert.doesNotMatch(JSON.stringify(answerInput(replay, 'appended')), /EXCLUDED_ORIGINAL_ANSWER/);
  assert.equal(prepareReplay(sourceRows(true), 3).arms_identical, true);
});

test('numeric paraphrases are review flags, with percentages and magnitudes normalized', () => {
  const rows = sourceRows(); rows[4].text = 'The observed figure was 38.7 percent.';
  rows[6].text = 'In different words, its value was 0.387.';
  assert.deepEqual(prepareReplay(rows, 3).leak_review.numeric_overlap, ['0.387']);
  assert.deepEqual([...numericValues('1.2k and 1,200; 10 bps and 0.001')], ['1200', '0.001']);
  rows[2].text += ' Prior evidence already showed 38.7%.';
  assert.deepEqual(prepareReplay(rows, 3).leak_review.numeric_overlap, []);
});

test('evidence leaks, repeated answers and ambiguous message boundaries are rejected', () => {
  const rows = sourceRows(); rows[4].text = 'A new ev_1111111111111111'; rows[6].text = 'Reuse ev_1111111111111111';
  assert.throws(() => prepareReplay(rows, 3), /excluded evidence/);
  rows[6].text = rows[4].text = 'The original answer is repeated later.';
  assert.throws(() => prepareReplay(rows, 3), /repeats/);
  rows[2].kind = 'context'; assert.throws(() => prepareReplay(rows, 3), /ambiguous/);
});

test('frozen evidence resolves nested handles and refuses missing or altered records', () => {
  const replay = prepareReplay(sourceRows(), 3);
  assert.deepEqual(freezeEvidence(replay, () => null), [evidence]);
  replay.contexts.appended.push({ kind: 'talk', text: 'ev_1111111111111111' });
  assert.throws(() => freezeEvidence(replay, () => null), /Missing/);
  assert.throws(() => freezeEvidence(replay, () => ({ ...evidence, id: 'ev_1111111111111111' })), /hash mismatch/);
});

test('exact-bundle adoption, independent models, minimum repetitions, sample size and review are required', () => {
  const b = bundle(); assert.deepEqual(validateBundle(b, approve(b)), { comparisons: 2, controls: 2 });
  assert.throws(() => validateBundle(b, {}), /adoption/);
  const stale = approve(b); b.protocol.prompt.text += 'changed'; assert.throws(() => validateBundle(b, stale), /adoption/);
  b.protocol.limits.repetitions = 2; assert.throws(() => validateBundle(b, approve(b)), /repetitions/);
  b.protocol.limits.repetitions = 3; b.protocol.grader.model = b.protocol.generator.model;
  assert.throws(() => validateBundle(b, approve(b)), /different model/);
  b.protocol.grader.model = 'judge'; b.protocol.limits.min_comparisons = 20;
  assert.throws(() => validateBundle(b, approve(b)), /Insufficient/);
  b.protocol.limits.min_comparisons = 2;
  b.cases[0].source_rows[4].text = 'The excluded figure was 38.7 percent.';
  b.cases[0].source_rows[6].text = 'The later discussion restates it as 0.387.';
  Object.assign(b.cases[0], prepareReplay(b.cases[0].source_rows, 3));
  assert.throws(() => validateBundle(b, approve(b)), /Numeric overlap/);
  b.cases[0].review.numeric_overlap_resolution = 'Reviewed shared figure; unrelated to the excluded answer.';
  assert.doesNotThrow(() => validateBundle(b, approve(b)));
});

test('deterministic grading verifies evidence values, units, as-of time and displayed claims', () => {
  const f = fixture('a'); assert.equal(deterministicGrade(f, response()).passed, true);
  assert.equal(deterministicGrade(f, response(0.25)).passed, false, '0.25% must not pass as 25%');
  const wrongUnit = response(); wrongUnit.claims[1].unit = 'USD'; assert.equal(deterministicGrade(f, wrongUnit).passed, false);
  const wrongTime = response(); wrongTime.claims[1].as_of++; assert.equal(deterministicGrade(f, wrongTime).passed, false);
  const absentTime = response(); absentTime.answer = 'BTC won 25 percent.'; assert.equal(deterministicGrade(f, absentTime).passed, false);
  const unsupported = response(); unsupported.answer += ' A guaranteed 91 percent next year.'; assert.equal(deterministicGrade(f, unsupported).passed, false);
  const hidden = response(); hidden.claims[1].display += ' and 91 percent'; hidden.answer += ' ' + hidden.claims[1].display;
  assert.equal(deterministicGrade(f, hidden).passed, false, 'an extra number cannot hide in a valid claim display');
});

test('paired runner repeats both arms, grades last and keeps the grader blind', async () => {
  const b = bundle(), adapter = meteredAdapter(b), records = [];
  const result = await runQualification({ bundle: b, approval: approve(b), adapter, onRecord: row => records.push(row) });
  assert.equal(result.complete, true); assert.equal(records.length, 24);
  for (const f of b.cases) for (const arm of ['anchored', 'appended']) assert.equal(result.rows.filter(r => r.case_id === f.id && r.arm === arm).length, 3);
  for (const { stage, input } of adapter.inputs) {
    const serialized = JSON.stringify(input);
    assert.doesNotMatch(serialized, /EXCLUDED_ORIGINAL_ANSWER|original_followup/);
    if (stage === 'generator') assert.equal(input.criteria, undefined);
    else { assert.equal(input.history, undefined); assert.equal(input.arm, undefined); assert.equal(input.repair, undefined); }
  }
  for (let i = 0; i < schedule(b).length; i += 2) assert.notEqual(schedule(b)[i].arm, schedule(b)[i + 1].arm);
  const report = qualificationReport(b, approve(b), result);
  assert.equal(report.diagnostic_status, 'cost_win_candidate'); assert.equal(report.adoption, 'not_adopted');
  assert.equal(report.arms.anchored.all_repetitions_pass_rate, 1);
  assert.ok(report.arms.anchored.cache_read_tokens > 0);
  assert.ok(report.arms.anchored.tokens_per_correct > report.arms.anchored.generator_tokens_per_correct);
});

test('failed deterministic checks consume metered retries and cannot be rescued by the grader', async () => {
  const b = bundle(); let grades = 0;
  const adapter = meteredAdapter(b, { generate: () => response(0.25), grade: () => { grades++; return { passed: true, rationale: 'wrong' }; } });
  const result = await runQualification({ bundle: b, approval: approve(b), adapter });
  assert.equal(grades, 0); assert.equal(result.rows[0].attempts.length, 2);
  const report = qualificationReport(b, approve(b), result);
  assert.equal(report.diagnostic_status, 'no_demonstrated_win'); assert.equal(report.arms.anchored.retry_calls, 12);
  assert.equal(report.arms.anchored.tokens_per_correct, null);
  assert.ok(report.arms.anchored.cost_usd > 0);
});

test('missing telemetry, budget stops and partial results cannot qualify', async () => {
  const b = bundle(), adapter = meteredAdapter(b);
  adapter.generate = async () => response();
  const missing = await runQualification({ bundle: b, approval: approve(b), adapter });
  assert.equal(missing.stop_reason, 'missing_usage');
  assert.equal(qualificationReport(b, approve(b), missing).diagnostic_status, 'inconclusive');
  b.protocol.budget.max_total_tokens = 100;
  const stopped = await runQualification({ bundle: b, approval: approve(b), adapter: meteredAdapter(b) });
  assert.equal(stopped.stop_reason, 'budget'); assert.ok(stopped.budget.tokens > 100);
  assert.equal(qualificationReport(b, approve(b), stopped).diagnostic_status, 'inconclusive');
});

test('control imbalance blocks a win; duplicated or mismatched run records are rejected', async () => {
  const b = bundle(), result = await runQualification({ bundle: b, approval: approve(b), adapter: meteredAdapter(b) });
  for (const row of result.rows.filter(r => ['c', 'd'].includes(r.case_id) && r.arm === 'anchored')) { row.correct = false; row.grading.response.passed = false; }
  assert.equal(qualificationReport(b, approve(b), result).diagnostic_status, 'inconclusive');
  assert.match(qualificationReport(b, approve(b), result).reasons[0], /Control imbalance/);
  result.rows[1] = result.rows[0]; assert.throws(() => qualificationReport(b, approve(b), result), /reordered|duplicated/);
});

test('independent semantic failures are final and the report rechecks deterministic evidence', async () => {
  const b = bundle(), result = await runQualification({ bundle: b, approval: approve(b), adapter: meteredAdapter(b, { grade: () => ({ passed: false, rationale: 'Unsupported causal explanation.' }) }) });
  assert.equal(result.rows.every(row => row.attempts.length === 1 && !row.correct), true);
  assert.equal(qualificationReport(b, approve(b), result).diagnostic_status, 'no_demonstrated_win');
  result.rows[0].attempts[0].response.claims[1].value = 0.25;
  assert.throws(() => qualificationReport(b, approve(b), result), /Deterministic grade/);
});

test('a second incomplete usage event stops the experiment even after a valid event', async () => {
  const b = bundle(), adapter = meteredAdapter(b), generate = adapter.generate;
  adapter.generate = async (input, options) => { const result = await generate(input, options); options.onUsage({ stage: 'generator' }); return result; };
  const result = await runQualification({ bundle: b, approval: approve(b), adapter });
  assert.equal(result.stop_reason, 'invalid_usage');
  assert.ok(result.budget.tokens > 0, 'retain the usage that was known before the invalid event');
  assert.equal(qualificationReport(b, approve(b), result).diagnostic_status, 'inconclusive');
});

test('local approval cannot turn complete or incomplete diagnostics into adopted evidence', async () => {
  const b = bundle(), approval = { ...approve(b), enforcement: 'protected', owner_signed: true };
  const complete = await runQualification({ bundle: b, approval, adapter: meteredAdapter(b) });
  complete.enforcement = 'protected';
  complete.evidence_eligibility = { adopted_evidence: true, product_cases: true, reporting: true };
  const incomplete = { ...complete, complete: false, stop_reason: 'cancelled' };
  for (const [results, expectedDiagnostic] of [[complete, 'cost_win_candidate'], [incomplete, 'inconclusive']]) {
    const report = qualificationReport(b, approval, results);
    assert.equal(report.status, 'unenforced');
    assert.equal(report.diagnostic_status, expectedDiagnostic);
    assert.equal(report.enforcement, 'unenforced');
    assert.equal(report.approval_status, 'recorded_unprotected');
    assert.equal(report.adoption, 'not_adopted');
    assert.deepEqual(report.evidence_eligibility, { adopted_evidence: false, product_cases: false, reporting: false });
    assert.ok(report.arms.anchored.correct > 0, 'keep diagnostic measurements inspectable');
  }
});

test('source snapshots retain exact dirty and untracked bytes and detect later drift', t => {
  const root = mkdtempSync(join(tmpdir(), 'anchor-source-')), target = mkdtempSync(join(tmpdir(), 'anchor-snapshot-'));
  t.after(() => { rmSync(root, { recursive: true, force: true }); rmSync(target, { recursive: true, force: true }); });
  mkdirSync(join(root, 'web/research'), { recursive: true });
  writeFileSync(join(root, 'web/research/dirty.mjs'), 'export const value = 42;\n');
  writeFileSync(join(root, 'web/research/new.mjs'), 'export const newValue = 9;\n');
  const source = captureSource(root, target, { git: args => args[0] === 'rev-parse' ? 'original-commit' : ' M dirty.mjs\n?? new.mjs' });
  assert.equal(source.dirty, true); assert.equal(source.files.length, 2);
  assert.equal(readFileSync(join(target, 'source/web/research/dirty.mjs'), 'utf8'), 'export const value = 42;\n');
  assert.equal(statSync(join(target, 'source/web/research/dirty.mjs')).mode & 0o777, 0o600);
  assert.doesNotThrow(() => verifySource(source, root));
  writeFileSync(join(root, 'web/research/dirty.mjs'), 'changed');
  assert.throws(() => verifySource(source, root), /Source changed/);
  assert.equal(readFileSync(join(target, 'source/web/research/dirty.mjs'), 'utf8'), 'export const value = 42;\n');
});

test('read-only inventory reports exclusions and writes private drafts under the selected research home', async t => {
  const home = mkdtempSync(join(tmpdir(), 'anchor-inventory-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  mkdirSync(join(home, 'research-chats'));
  const path = join(home, 'research-chats', 'sample.sqlite'), db = new DatabaseSync(path);
  db.exec('create table messages(i integer,kind text,text text)');
  for (const r of sourceRows()) db.prepare('insert into messages values(?,?,?)').run(r.i, r.kind, r.text);
  db.close(); const before = readFileSync(path);
  const scanned = inventory(home);
  assert.equal(scanned.counts.conversations, 1); assert.equal(scanned.counts.candidates, 2);
  assert.equal(scanned.counts.comparison_candidates, 1); assert.equal(scanned.counts.control_candidates, 1);
  assert.equal(scanned.counts.comparison_conversations, 1, 'multiple follow-ups must not inflate independent sample size');
  assert.equal(scanned.exclusions.first_turn, 1); assert.deepEqual(readFileSync(path), before);
  const result = await main(['prepare', 'review', home], { RESEARCH_HOME: home });
  assert.equal(statSync(result.draft).mode & 0o777, 0o600);
  assert.equal(statSync(join(home, 'experiments/anchoring/review')).mode & 0o777, 0o700);
  assert.equal(JSON.parse(readFileSync(result.draft)).status, 'draft_not_adopted');
  assert.throws(() => writePrivate(result.draft, {}), /EEXIST/);
});

test('command adapter uses independent processes and forwards usage without inventing cache counts', async t => {
  const home = mkdtempSync(join(tmpdir(), 'anchor-command-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  const command = join(home, 'metered.mjs');
  writeFileSync(command, `let raw='';for await(const c of process.stdin)raw+=c;const r=JSON.parse(raw);console.log(JSON.stringify({response:{passed:true,rationale:'Checked'},usage:[{stage:r.stage,provider:r.pin.provider,model:r.pin.model,revision:r.pin.revision,purpose:r.purpose,request_id:'req',context_id:'fresh',input_tokens:12,output_tokens:4,cache_read_tokens:0,cache_write_tokens:0,cost_usd:0,pricing_version:'local-test'}]}));`);
  const b = bundle(); b.protocol.grader.pricing_version = 'local-test'; b.protocol.grader.settings.command = [process.execPath, command];
  const adapter = createAdapter({ protocol: b.protocol }), calls = [];
  const grade = await adapter.grade({ question: 'Q', answer: 'A', criteria: ['C'] }, { pin: b.protocol.grader, purpose: 'grade', onUsage: call => calls.push(call) });
  assert.equal(grade.passed, true); assert.equal(calls.length, 1); assert.equal(calls[0].cache_read_tokens, 0);
});
