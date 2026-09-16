import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import {
  ARM_IDS,
  DEFAULT_DEFINITION_PATH,
  METRIC_IDS,
  TRACE_STEPS,
  aggregateResults,
  loadDefinition,
  renderScorecard,
  validateDefinition,
  validateResult,
} from "./gestion-velora-lighthouse.mjs";

const definition = loadDefinition(DEFAULT_DEFINITION_PATH);
const cliPath = fileURLToPath(new URL("./gestion-velora-lighthouse.mjs", import.meta.url));

function scorecardCli(t, results = []) {
  const dir = mkdtempSync(join(tmpdir(), "hsm-velora-readiness-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const resultsPath = join(dir, "results");
  const reportPath = join(dir, "scorecard.md");
  mkdirSync(resultsPath);
  if (results.length) writeFileSync(join(resultsPath, "cases.json"), JSON.stringify(results));
  return (...flags) => {
    const result = spawnSync(process.execPath, [
      cliPath, "--results", resultsPath, "--out", reportPath, ...flags,
    ], { cwd: dir, encoding: "utf8", timeout: 10_000, maxBuffer: 1024 * 1024 });
    assert.ifError(result.error);
    assert.equal(result.signal, null, result.stderr);
    return { ...result, report: existsSync(reportPath) ? readFileSync(reportPath, "utf8") : null };
  };
}

function completeMatrix(withTrace = true) {
  return ARM_IDS.flatMap((arm) => definition.cases.map((item, index) =>
    completeResult(arm, item.id, index, withTrace && arm === "company_os" && index === 0),
  ));
}

function ref(type, id, digest = `sha256-${id}`) {
  return { type, id, digest };
}

function completeResult(arm, caseId, index, withTrace = false) {
  const prefix = `${arm}-${caseId}`;
  const inputRef = definition.cases.find((item) => item.id === caseId).input_ref;
  const inputDigest = `sha256-frozen-input-${caseId}`;
  const evidence = [
    ref("input", inputRef, inputDigest),
    ref("timing", `${prefix}-timing`),
    ref("time_log", `${prefix}-time`),
    ref("independent_review", `${prefix}-review`),
    ref("rework_log", `${prefix}-rework`),
    ref("escalation", `${prefix}-escalation`),
    ref("cost_receipt", `${prefix}-cost`),
    ref("memory", `${prefix}-memory`),
  ];
  const byType = Object.fromEntries(evidence.map((item) => [item.type, item]));
  const offset = arm === "manual" ? 0 : arm === "model_only" ? 4 : 9;
  const measurements = {
    correctness_pct: { value: 80 + offset + (index % 3), evidence_ref: byType.independent_review },
    cycle_time_seconds: { value: 900 - offset * 12 + index, evidence_ref: byType.timing },
    human_minutes: { value: 18 - offset / 3 + index / 10, evidence_ref: byType.time_log },
    rework_count: { value: Math.max(0, 2 - Math.floor(offset / 5)), evidence_ref: byType.rework_log },
    escalation_count: { value: index % 2, evidence_ref: byType.escalation },
    model_tool_cost_usd: { value: arm === "manual" ? 0 : 0.02 + index / 100, evidence_ref: byType.cost_receipt },
    knowledge_reused_next_run: {
      value: caseId === "board_minutes_01" ? "not_applicable" : arm === "company_os" || index % 2 === 0,
      evidence_ref: byType.memory,
    },
  };
  const runId = `${prefix}-run`;
  const humanMinutes = measurements.human_minutes.value;
  const correctness = measurements.correctness_pct.value;
  const result = {
    kind: "result",
    schema: "hsm.company_os.gestion_velora_lighthouse.v1",
    lighthouse_id: definition.id,
    case_id: caseId,
    arm,
    execution_mode: arm === "manual"
      ? "manual"
      : arm === "model_only"
        ? "model_only_cli"
        : "company_os_native_codex",
    outcome: {
      execution_status: "succeeded",
      deliverable_status: "accepted",
      review_status: "passed",
      distribution_status: "not_applicable",
    },
    operator_effort: {
      setup_seconds: humanMinutes * 60,
      supervision_seconds: 0,
      correction_seconds: 0,
      recovery_seconds: 0,
      review_seconds: 0,
      evidence_ref: byType.time_log,
    },
    independent_review: {
      status: "completed",
      blinded_to_arm: true,
      reviewer_id: "independent-reviewer-1",
      rubric_digest: "sha256-frozen-review-rubric-v1",
      evidence_ref: byType.independent_review,
      dimension_scores: definition.review_rubric.dimensions.map((dimension) => ({
        dimension_id: dimension.id,
        score_pct: correctness,
      })),
      critical_failures: [],
      correctness_pct: correctness,
    },
    provider: arm === "model_only" ? "test-model" : arm,
    run_id: runId,
    input_ref: inputRef,
    input_digest: inputDigest,
    task_brief_digest: `sha256-frozen-task-brief-${caseId}`,
    review_rubric_digest: "sha256-frozen-review-rubric-v1",
    reviewer_id: "independent-reviewer-1",
    evidence,
    measurements,
  };
  if (arm === "company_os") {
    result.company_os = {
      company_id: "gestion-velora-test-tenant",
      task_id: `${prefix}-task`,
      run_id: runId,
      receipt_ids: [`${prefix}-receipt`],
    };
  }
  if (withTrace) {
    const traceRefs = [byType.input, byType.task ?? ref("task", `${prefix}-task`), byType.memory, byType.escalation, byType.independent_review, ref("skill", `${prefix}-skill`)];
    result.evidence.push(traceRefs[1], traceRefs[5]);
    result.trace = TRACE_STEPS.map((step, traceIndex) => ({
      step,
      label: `${step} evidence`,
      evidence_ref: traceRefs[traceIndex],
    }));
  }
  return result;
}

test("the Velora definition is exactly ten cases, seven metrics, and three arms", () => {
  const validation = validateDefinition(definition);
  assert.deepEqual(validation.errors, []);
  assert.equal(definition.cases.length, 10);
  assert.deepEqual(definition.arms.map((arm) => arm.id), ARM_IDS);
  assert.deepEqual(definition.metrics.map((metric) => metric.id), METRIC_IDS);
  assert.deepEqual(definition.trace_steps, TRACE_STEPS);
});

test("an empty run set renders unknowns and cannot imply a buyer result", () => {
  const aggregate = aggregateResults(definition, []);
  assert.equal(aggregate.ready, false);
  assert.equal(aggregate.arms.manual.completeCases, 0);
  const report = renderScorecard(definition, aggregate, { generatedAt: "2026-09-03T00:00:00.000Z" });
  assert.match(report, /Status: NOT_READY/);
  assert.match(report, /No buyer-facing performance claim is emitted yet/);
  assert.match(report, /\| Existing\/manual process \| 0\/10 \| — \|/);
  assert.match(report, /\*\*Not recorded\.\*\*/);
});

test("a supplied number without its allowed evidence reference is invalid", () => {
  const result = completeResult("manual", "board_minutes_01", 0);
  result.measurements.correctness_pct.evidence_ref = ref("timing", "wrong-evidence-type");
  const validation = validateResult(result, definition);
  assert.equal(validation.status, "invalid");
  assert.ok(validation.errors.some((error) => error.includes("correctness_pct.evidence_ref.type")));
});

test("Company OS results refuse an ambiguous umbrella execution label", () => {
  const result = completeResult("company_os", "board_minutes_01", 0);
  result.execution_mode = "company_os";
  result.outcome = {
    execution_status: "succeeded",
    deliverable_status: "accepted",
    review_status: "passed",
    distribution_status: "not_applicable",
  };
  result.operator_effort = {
    setup_seconds: 300,
    supervision_seconds: 180,
    correction_seconds: 0,
    recovery_seconds: 0,
    review_seconds: 540,
    evidence_ref: result.measurements.human_minutes.evidence_ref,
  };
  result.measurements.human_minutes.value = 17;

  const validation = validateResult(result, definition);
  assert.equal(validation.status, "invalid");
  assert.ok(validation.errors.some((error) => error.includes("execution_mode")));
});

test("execution success cannot be mistaken for an accepted deliverable", () => {
  const result = completeResult("model_only", "board_minutes_01", 0);
  result.execution_mode = "model_only_local";
  result.outcome = {
    execution_status: "failed",
    deliverable_status: "accepted",
    review_status: "passed",
    distribution_status: "not_applicable",
  };
  result.operator_effort = {
    setup_seconds: 120,
    supervision_seconds: 180,
    correction_seconds: 120,
    recovery_seconds: 0,
    review_seconds: 420,
    evidence_ref: result.measurements.human_minutes.evidence_ref,
  };
  result.measurements.human_minutes.value = 14;

  const validation = validateResult(result, definition);
  assert.equal(validation.status, "invalid");
  assert.ok(validation.errors.some((error) => error.includes("outcome.deliverable_status")));
});

test("total operator effort must reconcile to the human-minutes measurement", () => {
  const result = completeResult("manual", "board_minutes_01", 0);
  result.execution_mode = "manual";
  result.outcome = {
    execution_status: "succeeded",
    deliverable_status: "accepted",
    review_status: "passed",
    distribution_status: "not_applicable",
  };
  result.operator_effort = {
    setup_seconds: 60,
    supervision_seconds: 60,
    correction_seconds: 60,
    recovery_seconds: 60,
    review_seconds: 60,
    evidence_ref: result.measurements.human_minutes.evidence_ref,
  };
  result.measurements.human_minutes.value = 18;

  const validation = validateResult(result, definition);
  assert.equal(validation.status, "invalid");
  assert.ok(validation.errors.some((error) => error.includes("operator_effort")));
});

test("independent review must be blinded and its weighted dimensions must reconcile", () => {
  const result = completeResult("company_os", "board_minutes_01", 0);
  result.independent_review.blinded_to_arm = false;
  result.independent_review.dimension_scores[0].score_pct = 0;

  const validation = validateResult(result, definition);
  assert.equal(validation.status, "invalid");
  assert.ok(validation.errors.some((error) => error.includes("blinded_to_arm")));
  assert.ok(validation.errors.some((error) => error.includes("correctness_pct")));
});

test("the full three-arm matrix becomes buyer-reviewable only with a complete Company OS trace", () => {
  const results = [];
  for (const arm of ARM_IDS) {
    for (const [index, item] of definition.cases.entries()) {
      results.push(completeResult(arm, item.id, index, arm === "company_os" && index === 0));
    }
  }
  const aggregate = aggregateResults(definition, results);
  assert.deepEqual(aggregate.errors, []);
  assert.equal(aggregate.ready, true);
  assert.equal(aggregate.arms.manual.completeCases, 10);
  assert.equal(aggregate.arms.model_only.completeCases, 10);
  assert.equal(aggregate.arms.company_os.completeCases, 10);
  assert.equal(aggregate.arms.company_os.traceCount, 1);
  assert.equal(aggregate.arms.company_os.metrics.correctness_pct.count, 10);
  const report = renderScorecard(definition, aggregate, { generatedAt: "2026-09-03T00:00:00.000Z" });
  assert.match(report, /Status: READY_FOR_BUYER_REVIEW/);
  assert.match(report, /Manual versus Company OS/);
  assert.match(report, /task `company_os-board_minutes_01-task`/);
  assert.match(report, /Company OS − manual/);
  assert.match(report, /company_os_native_codex/);
  assert.match(report, /Setup/);
  assert.match(report, /Supervision/);
});

test("partial evidence stays partial and never becomes a zero", () => {
  const result = completeResult("company_os", "board_minutes_01", 0);
  delete result.measurements.cycle_time_seconds;
  delete result.measurements.model_tool_cost_usd;
  const validation = validateResult(result, definition);
  assert.equal(validation.status, "partial");
  const aggregate = aggregateResults(definition, [result]);
  assert.equal(aggregate.ready, false);
  assert.equal(aggregate.arms.company_os.metrics.cycle_time_seconds.count, 0);
  assert.equal(aggregate.arms.company_os.metrics.model_tool_cost_usd.count, 0);
  const report = renderScorecard(definition, aggregate, { generatedAt: "2026-09-03T00:00:00.000Z" });
  assert.match(report, /\| Company OS \| 0\/10 \| 89\.0 \(n=1\) \| — \|/);
  assert.match(report, /No buyer-facing performance claim is emitted yet/);
});

test("duplicate arm/case records invalidate readiness rather than selecting a winner", () => {
  const first = completeResult("manual", "board_minutes_01", 0);
  const duplicate = completeResult("manual", "board_minutes_01", 0);
  const aggregate = aggregateResults(definition, [first, duplicate]);
  assert.equal(aggregate.ready, false);
  assert.ok(aggregate.errors.some((error) => error.includes("duplicate arm/case record")));
});

test("cross-arm input, task brief, rubric, and reviewer drift invalidate readiness", () => {
  const manual = completeResult("manual", "board_minutes_01", 0);
  const modelOnly = completeResult("model_only", "board_minutes_01", 0);
  modelOnly.input_digest = "sha256-different-input";
  modelOnly.task_brief_digest = "sha256-different-task-brief";
  modelOnly.review_rubric_digest = "sha256-different-rubric";
  modelOnly.reviewer_id = "different-reviewer";

  const aggregate = aggregateResults(definition, [manual, modelOnly]);
  assert.equal(aggregate.ready, false);
  for (const field of [
    "input_digest",
    "task_brief_digest",
    "review_rubric_digest",
    "reviewer_id",
  ]) {
    assert.ok(aggregate.errors.some((error) => error.includes(field)), field);
  }
});

test("strict CLI rejects an empty results directory while preserving the diagnostic report", (t) => {
  const result = scorecardCli(t)("--require-ready");
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.report, /Status: NOT_READY/);
  assert.match(result.report, /\| Existing\/manual process \| 0\/10 \|/);
  assert.match(result.stderr, /NOT_READY/);
});

test("strict CLI rejects partial case coverage", (t) => {
  const result = scorecardCli(t, [completeResult("manual", "board_minutes_01", 0)])("--require-ready");
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.report, /Status: NOT_READY/);
});

test("strict CLI rejects a complete matrix without a Company OS trace", (t) => {
  const result = scorecardCli(t, completeMatrix(false))("--require-ready");
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.report, /Status: NOT_READY/);
  assert.match(result.report, /\*\*Not recorded\.\*\*/);
});

test("strict CLI accepts a complete matrix with the required trace", (t) => {
  const result = scorecardCli(t, completeMatrix())("--require-ready");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.report, /Status: READY_FOR_BUYER_REVIEW/);
  assert.equal(result.stderr, "");
});

test("strict CLI preserves invalid-evidence errors", (t) => {
  const invalid = completeResult("manual", "board_minutes_01", 0);
  delete invalid.input_digest;
  const result = scorecardCli(t, [invalid])("--require-ready");
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /Evidence input has/);
  assert.match(result.report, /Status: NOT_READY/);
});

test("report-only CLI can still generate an incomplete scorecard successfully", (t) => {
  const result = scorecardCli(t)();
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.report, /Status: NOT_READY/);
  assert.equal(result.stderr, "");
});

test("definition-only validation remains independent of readiness", (t) => {
  const result = scorecardCli(t)("--validate");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Definition valid:/);
});

test("definition-only validation cannot bypass strict readiness", (t) => {
  const result = scorecardCli(t)("--require-ready", "--validate");
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /cannot combine --validate with --require-ready/);
  assert.doesNotMatch(result.stdout, /Definition valid:/);
});
