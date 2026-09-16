#!/usr/bin/env node

/**
 * Evidence-gated scorecard for the Gestion Velora board-minutes lighthouse.
 *
 * This script deliberately does not run a model or infer missing measurements.
 * The three arms are executed by their respective operators/runtimes and emit
 * one JSON object per case. This tool validates those records, aggregates only
 * evidence-backed values, and renders a buyer-readable report.
 */

import {
  existsSync,
  lstatSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
export const DEFAULT_DEFINITION_PATH = join(
  REPO_ROOT,
  "packs/gestion-velora-property-management/lighthouse/board-minutes-lighthouse.v1.json",
);

export const ARM_IDS = ["manual", "model_only", "company_os"];
export const METRIC_IDS = [
  "correctness_pct",
  "cycle_time_seconds",
  "human_minutes",
  "rework_count",
  "escalation_count",
  "model_tool_cost_usd",
  "knowledge_reused_next_run",
];
export const TRACE_STEPS = [
  "real_input",
  "assigned_agent_and_task",
  "company_memory_and_tools",
  "approval_or_escalation",
  "verified_result",
  "reusable_memory_or_skill",
];
export const EXECUTION_MODES_BY_ARM = {
  manual: new Set(["manual"]),
  model_only: new Set(["model_only_cli"]),
  company_os: new Set([
    "company_os_attended_external_runner",
    "company_os_native_codex",
  ]),
};
const EXECUTION_STATUSES = new Set(["not_started", "running", "succeeded", "failed", "unresolved"]);
const DELIVERABLE_STATUSES = new Set(["not_produced", "draft_ready", "accepted", "rejected"]);
const REVIEW_STATUSES = new Set(["not_started", "pending", "passed", "failed"]);
const DISTRIBUTION_STATUSES = new Set(["not_applicable", "not_started", "pending", "sent", "failed", "unresolved"]);
const OPERATOR_EFFORT_FIELDS = [
  "setup_seconds",
  "supervision_seconds",
  "correction_seconds",
  "recovery_seconds",
  "review_seconds",
];

const NUMERIC_METRICS = new Set(METRIC_IDS.filter((metric) => metric !== "knowledge_reused_next_run"));
const EVIDENCE_TYPES = new Set([
  "input",
  "timing",
  "time_log",
  "independent_review",
  "task",
  "run",
  "receipt",
  "rework_log",
  "escalation",
  "cost_receipt",
  "memory",
  "skill",
  "source",
]);
const METRIC_EVIDENCE_TYPES = {
  correctness_pct: new Set(["independent_review"]),
  cycle_time_seconds: new Set(["timing"]),
  human_minutes: new Set(["time_log"]),
  rework_count: new Set(["rework_log", "task", "run"]),
  escalation_count: new Set(["escalation", "task", "run"]),
  model_tool_cost_usd: new Set(["cost_receipt"]),
  knowledge_reused_next_run: new Set(["memory", "skill", "source"]),
};

function isRecord(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function nonEmptyString(value) {
  return typeof value === "string" && value.trim().length > 0;
}

function issue(path, detail) {
  return `${path}: ${detail}`;
}

function evidenceKey(ref) {
  return `${ref.type}:${ref.id}`;
}

function caseIds(definition) {
  return new Set((definition.cases ?? []).map((item) => item.id));
}

function readJsonFile(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

export function loadDefinition(path = DEFAULT_DEFINITION_PATH) {
  return readJsonFile(resolve(path));
}

/**
 * Validate the definition separately from JSON Schema so the CLI remains
 * dependency-free and tests can exercise the exact product gate.
 */
export function validateDefinition(definition, { repoRoot = REPO_ROOT } = {}) {
  const errors = [];
  const warnings = [];
  if (!isRecord(definition)) {
    return { errors: ["definition: expected an object"], warnings };
  }

  if (definition.kind !== "definition") errors.push(issue("kind", "must be definition"));
  if (definition.schema !== "hsm.company_os.gestion_velora_lighthouse.v1") {
    errors.push(issue("schema", "must be hsm.company_os.gestion_velora_lighthouse.v1"));
  }
  if (definition.id !== "gestion-velora-board-minutes") {
    errors.push(issue("id", "must be gestion-velora-board-minutes"));
  }
  if (!nonEmptyString(definition.version)) errors.push(issue("version", "is required"));
  if (!nonEmptyString(definition.promise)) errors.push(issue("promise", "is required"));

  if (!isRecord(definition.review_rubric)) {
    errors.push(issue("review_rubric", "is required"));
  } else {
    if (!nonEmptyString(definition.review_rubric.version)) {
      errors.push(issue("review_rubric.version", "is required"));
    }
    const passingScore = definition.review_rubric.passing_score_pct;
    if (typeof passingScore !== "number" || passingScore < 0 || passingScore > 100) {
      errors.push(issue("review_rubric.passing_score_pct", "must be between 0 and 100"));
    }
    const dimensions = Array.isArray(definition.review_rubric.dimensions)
      ? definition.review_rubric.dimensions
      : [];
    const dimensionIds = new Set();
    let totalWeight = 0;
    for (const [index, dimension] of dimensions.entries()) {
      if (!isRecord(dimension)) {
        errors.push(issue(`review_rubric.dimensions[${index}]`, "must be an object"));
        continue;
      }
      if (!nonEmptyString(dimension.id)) {
        errors.push(issue(`review_rubric.dimensions[${index}].id`, "is required"));
      } else if (dimensionIds.has(dimension.id)) {
        errors.push(issue(`review_rubric.dimensions[${index}].id`, "must be unique"));
      } else {
        dimensionIds.add(dimension.id);
      }
      if (!nonEmptyString(dimension.description)) {
        errors.push(issue(`review_rubric.dimensions[${index}].description`, "is required"));
      }
      if (typeof dimension.weight !== "number" || !Number.isFinite(dimension.weight) || dimension.weight <= 0) {
        errors.push(issue(`review_rubric.dimensions[${index}].weight`, "must be positive"));
      } else {
        totalWeight += dimension.weight;
      }
    }
    if (dimensions.length === 0) errors.push(issue("review_rubric.dimensions", "must not be empty"));
    if (Math.abs(totalWeight - 1) > 1e-9) {
      errors.push(issue("review_rubric.dimensions", `weights must total 1 (got ${totalWeight})`));
    }
  }

  if (!isRecord(definition.company)) {
    errors.push(issue("company", "is required"));
  } else {
    if (!nonEmptyString(definition.company.id)) errors.push(issue("company.id", "is required"));
    if (definition.company.name !== "Gestion Velora") {
      errors.push(issue("company.name", "must be Gestion Velora"));
    }
  }

  if (!isRecord(definition.workflow)) {
    errors.push(issue("workflow", "is required"));
  } else {
    if (definition.workflow.id !== "board-minutes") errors.push(issue("workflow.id", "must be board-minutes"));
    if (!nonEmptyString(definition.workflow.version)) errors.push(issue("workflow.version", "is required"));
    if (!nonEmptyString(definition.workflow.title)) errors.push(issue("workflow.title", "is required"));
    const source = definition.workflow.source_playbook;
    if (!nonEmptyString(source)) {
      errors.push(issue("workflow.source_playbook", "is required"));
    } else if (!existsSync(join(repoRoot, source))) {
      errors.push(issue("workflow.source_playbook", `file not found: ${source}`));
    }
  }

  const arms = Array.isArray(definition.arms) ? definition.arms : [];
  if (arms.length !== ARM_IDS.length) {
    errors.push(issue("arms", `must contain exactly ${ARM_IDS.length} arms`));
  }
  const seenArms = new Set();
  for (const [index, arm] of arms.entries()) {
    if (!isRecord(arm)) {
      errors.push(issue(`arms[${index}]`, "must be an object"));
      continue;
    }
    if (!ARM_IDS.includes(arm.id)) errors.push(issue(`arms[${index}].id`, `unsupported arm ${String(arm.id)}`));
    if (seenArms.has(arm.id)) errors.push(issue(`arms[${index}].id`, `duplicate arm ${arm.id}`));
    seenArms.add(arm.id);
    if (!nonEmptyString(arm.label)) errors.push(issue(`arms[${index}].label`, "is required"));
    if (!nonEmptyString(arm.description)) errors.push(issue(`arms[${index}].description`, "is required"));
  }
  for (const arm of ARM_IDS) {
    if (!seenArms.has(arm)) errors.push(issue("arms", `missing ${arm}`));
  }

  const metrics = Array.isArray(definition.metrics) ? definition.metrics : [];
  if (metrics.length !== METRIC_IDS.length) {
    errors.push(issue("metrics", `must contain exactly ${METRIC_IDS.length} metrics`));
  }
  const seenMetrics = new Set();
  for (const [index, metric] of metrics.entries()) {
    if (!isRecord(metric)) {
      errors.push(issue(`metrics[${index}]`, "must be an object"));
      continue;
    }
    if (!METRIC_IDS.includes(metric.id)) errors.push(issue(`metrics[${index}].id`, `unsupported metric ${String(metric.id)}`));
    if (seenMetrics.has(metric.id)) errors.push(issue(`metrics[${index}].id`, `duplicate metric ${metric.id}`));
    seenMetrics.add(metric.id);
    for (const field of ["label", "unit", "source"]) {
      if (!nonEmptyString(metric[field])) errors.push(issue(`metrics[${index}].${field}`, "is required"));
    }
  }
  for (const metric of METRIC_IDS) {
    if (!seenMetrics.has(metric)) errors.push(issue("metrics", `missing ${metric}`));
  }

  const cases = Array.isArray(definition.cases) ? definition.cases : [];
  if (cases.length !== 10) errors.push(issue("cases", "must contain exactly 10 cases"));
  const seenCases = new Set();
  for (const [index, item] of cases.entries()) {
    if (!isRecord(item)) {
      errors.push(issue(`cases[${index}]`, "must be an object"));
      continue;
    }
    if (!/^board_minutes_[0-9]{2}$/.test(String(item.id))) errors.push(issue(`cases[${index}].id`, "must match board_minutes_NN"));
    if (seenCases.has(item.id)) errors.push(issue(`cases[${index}].id`, `duplicate case ${item.id}`));
    seenCases.add(item.id);
    for (const field of ["id", "title", "input_ref", "language"]) {
      if (!nonEmptyString(item[field])) errors.push(issue(`cases[${index}].${field}`, "is required"));
    }
    if (!Array.isArray(item.review_focus) || item.review_focus.length === 0) {
      errors.push(issue(`cases[${index}].review_focus`, "must contain at least one review focus"));
    }
  }
  const expectedCases = Array.from({ length: 10 }, (_, index) => `board_minutes_${String(index + 1).padStart(2, "0")}`);
  for (const expected of expectedCases) {
    if (!seenCases.has(expected)) errors.push(issue("cases", `missing ${expected}`));
  }

  const traceSteps = Array.isArray(definition.trace_steps) ? definition.trace_steps : [];
  if (traceSteps.length !== TRACE_STEPS.length || new Set(traceSteps).size !== traceSteps.length) {
    errors.push(issue("trace_steps", "must contain the six unique canonical trace steps"));
  }
  for (const step of TRACE_STEPS) {
    if (!traceSteps.includes(step)) errors.push(issue("trace_steps", `missing ${step}`));
  }
  if (!isRecord(definition.case_contract)) {
    warnings.push(issue("case_contract", "missing; replay boundaries should be documented"));
  }
  return { errors, warnings };
}

function validateEvidenceRef(ref, path) {
  const errors = [];
  if (!isRecord(ref)) return [issue(path, "must be an object")];
  if (!EVIDENCE_TYPES.has(ref.type)) errors.push(issue(`${path}.type`, `unsupported evidence type ${String(ref.type)}`));
  if (!nonEmptyString(ref.id)) errors.push(issue(`${path}.id`, "is required"));
  return errors;
}

function valueWithinRange(metric, value) {
  if (NUMERIC_METRICS.has(metric)) {
    return typeof value === "number" && Number.isFinite(value) && value >= 0 &&
      (metric !== "correctness_pct" || value <= 100);
  }
  return typeof value === "boolean" || value === "not_applicable";
}

function missingMeasurementWarnings(measurements, caseId) {
  return METRIC_IDS
    .filter((metric) => !Object.prototype.hasOwnProperty.call(measurements, metric))
    .map((metric) => issue(`measurements.${metric}`, `not recorded for ${caseId}`));
}

/**
 * A result may be partial while a run is in progress. Missing metrics become
 * warnings and render as unknown. Any supplied value without a matching
 * evidence record is an error and cannot enter an aggregate.
 */
export function validateResult(result, definition) {
  const errors = [];
  const warnings = [];
  if (!isRecord(result)) return { errors: ["result: expected an object"], warnings, status: "invalid" };
  if (result.kind !== "result") errors.push(issue("kind", "must be result"));
  if (result.schema !== "hsm.company_os.gestion_velora_lighthouse.v1") errors.push(issue("schema", "has the wrong schema"));
  if (result.lighthouse_id !== definition.id) errors.push(issue("lighthouse_id", `must be ${definition.id}`));
  if (!caseIds(definition).has(result.case_id)) errors.push(issue("case_id", `unknown case ${String(result.case_id)}`));
  if (!ARM_IDS.includes(result.arm)) errors.push(issue("arm", `unsupported arm ${String(result.arm)}`));
  if (!nonEmptyString(result.run_id)) errors.push(issue("run_id", "is required"));
  const allowedModes = EXECUTION_MODES_BY_ARM[result.arm];
  if (!nonEmptyString(result.execution_mode)) {
    errors.push(issue("execution_mode", "is required and must name the path that actually ran"));
  } else if (!allowedModes?.has(result.execution_mode)) {
    errors.push(issue(
      "execution_mode",
      `unsupported for ${String(result.arm)}; expected ${allowedModes ? Array.from(allowedModes).join(" or ") : "a known arm"}`,
    ));
  }
  for (const field of [
    "input_ref",
    "input_digest",
    "task_brief_digest",
    "review_rubric_digest",
    "reviewer_id",
  ]) {
    if (!nonEmptyString(result[field])) errors.push(issue(field, "is required for cross-arm comparability"));
  }
  const caseDefinition = definition.cases?.find((item) => item.id === result.case_id);
  if (caseDefinition && result.input_ref !== caseDefinition.input_ref) {
    errors.push(issue("input_ref", `must equal the frozen case reference ${caseDefinition.input_ref}`));
  }

  const evidence = Array.isArray(result.evidence) ? result.evidence : [];
  if (evidence.length === 0) errors.push(issue("evidence", "at least one evidence reference is required"));
  const evidenceKeys = new Set();
  for (const [index, ref] of evidence.entries()) {
    errors.push(...validateEvidenceRef(ref, `evidence[${index}]`));
    if (isRecord(ref) && nonEmptyString(ref.type) && nonEmptyString(ref.id)) {
      const key = evidenceKey(ref);
      if (evidenceKeys.has(key)) errors.push(issue(`evidence[${index}]`, `duplicate reference ${key}`));
      evidenceKeys.add(key);
    }
  }
  if (nonEmptyString(result.input_ref) && nonEmptyString(result.input_digest)) {
    const inputEvidence = evidence.find(
      (ref) => ref?.type === "input" && ref?.id === result.input_ref,
    );
    if (!inputEvidence || inputEvidence.digest !== result.input_digest) {
      errors.push(issue("evidence", "must include the frozen input_ref with the exact input_digest"));
    }
  }

  const outcome = result.outcome;
  if (!isRecord(outcome)) {
    errors.push(issue("outcome", "is required"));
  } else {
    if (!EXECUTION_STATUSES.has(outcome.execution_status)) {
      errors.push(issue("outcome.execution_status", "has an unsupported value"));
    }
    if (!DELIVERABLE_STATUSES.has(outcome.deliverable_status)) {
      errors.push(issue("outcome.deliverable_status", "has an unsupported value"));
    }
    if (!REVIEW_STATUSES.has(outcome.review_status)) {
      errors.push(issue("outcome.review_status", "has an unsupported value"));
    }
    if (!DISTRIBUTION_STATUSES.has(outcome.distribution_status)) {
      errors.push(issue("outcome.distribution_status", "has an unsupported value"));
    }
    if (outcome.deliverable_status === "accepted" &&
        (outcome.execution_status !== "succeeded" || outcome.review_status !== "passed")) {
      errors.push(issue(
        "outcome.deliverable_status",
        "accepted requires succeeded execution and passed review",
      ));
    }
    if (outcome.deliverable_status === "draft_ready" && outcome.execution_status !== "succeeded") {
      errors.push(issue("outcome.deliverable_status", "draft_ready requires succeeded execution"));
    }
    if (outcome.deliverable_status === "rejected" && outcome.review_status !== "failed") {
      errors.push(issue("outcome.review_status", "rejected deliverables require failed review"));
    }
    if (["failed", "unresolved", "not_started", "running"].includes(outcome.execution_status) &&
        outcome.deliverable_status === "accepted") {
      errors.push(issue("outcome.deliverable_status", "cannot be accepted before execution succeeds"));
    }
    if (outcome.distribution_status === "sent" && outcome.deliverable_status !== "accepted") {
      errors.push(issue("outcome.distribution_status", "sent requires an accepted deliverable"));
    }
  }

  const measurements = isRecord(result.measurements) ? result.measurements : {};
  for (const metric of METRIC_IDS) {
    const measurement = measurements[metric];
    if (measurement === undefined) continue;
    if (!isRecord(measurement)) {
      errors.push(issue(`measurements.${metric}`, "must be an object with value and evidence_ref"));
      continue;
    }
    if (!Object.prototype.hasOwnProperty.call(measurement, "value")) {
      errors.push(issue(`measurements.${metric}.value`, "is required"));
    } else if (!valueWithinRange(metric, measurement.value)) {
      errors.push(issue(`measurements.${metric}.value`, "has an invalid value"));
    }
    if (!isRecord(measurement.evidence_ref)) {
      errors.push(issue(`measurements.${metric}.evidence_ref`, "is required"));
      continue;
    }
    errors.push(...validateEvidenceRef(measurement.evidence_ref, `measurements.${metric}.evidence_ref`));
    if (nonEmptyString(measurement.evidence_ref.type) && nonEmptyString(measurement.evidence_ref.id)) {
      const refKey = evidenceKey(measurement.evidence_ref);
      if (!evidenceKeys.has(refKey)) {
        errors.push(issue(`measurements.${metric}.evidence_ref`, `does not appear in evidence (${refKey})`));
      }
      const acceptedTypes = METRIC_EVIDENCE_TYPES[metric];
      if (acceptedTypes && !acceptedTypes.has(measurement.evidence_ref.type)) {
        errors.push(issue(`measurements.${metric}.evidence_ref.type`, `must be one of ${Array.from(acceptedTypes).join(", ")}`));
      }
    }
    if (metric === "knowledge_reused_next_run" && measurement.value === "not_applicable" && result.case_id !== "board_minutes_01") {
      errors.push(issue(`measurements.${metric}.value`, "not_applicable is only allowed for board_minutes_01"));
    }
  }
  warnings.push(...missingMeasurementWarnings(measurements, result.case_id));

  const operatorEffort = result.operator_effort;
  if (!isRecord(operatorEffort)) {
    errors.push(issue("operator_effort", "is required"));
  } else {
    let totalSeconds = 0;
    for (const field of OPERATOR_EFFORT_FIELDS) {
      const value = operatorEffort[field];
      if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
        errors.push(issue(`operator_effort.${field}`, "must be a non-negative finite number"));
      } else {
        totalSeconds += value;
      }
    }
    errors.push(...validateEvidenceRef(operatorEffort.evidence_ref, "operator_effort.evidence_ref"));
    if (isRecord(operatorEffort.evidence_ref)) {
      const refKey = evidenceKey(operatorEffort.evidence_ref);
      if (operatorEffort.evidence_ref.type !== "time_log") {
        errors.push(issue("operator_effort.evidence_ref.type", "must be time_log"));
      }
      if (!evidenceKeys.has(refKey)) {
        errors.push(issue("operator_effort.evidence_ref", `does not appear in evidence (${refKey})`));
      }
    }
    const recordedMinutes = measurements.human_minutes?.value;
    if (typeof recordedMinutes === "number" && Number.isFinite(recordedMinutes) &&
        Math.abs(totalSeconds / 60 - recordedMinutes) > (1 / 60)) {
      errors.push(issue(
        "operator_effort",
        `breakdown totals ${(totalSeconds / 60).toFixed(2)} minutes but human_minutes is ${recordedMinutes}`,
      ));
    }
  }

  const review = result.independent_review;
  if (!isRecord(review)) {
    errors.push(issue("independent_review", "is required"));
  } else {
    if (review.status !== "completed") {
      errors.push(issue("independent_review.status", "must be completed"));
    }
    if (review.blinded_to_arm !== true) {
      errors.push(issue("independent_review.blinded_to_arm", "must be true"));
    }
    if (review.reviewer_id !== result.reviewer_id) {
      errors.push(issue("independent_review.reviewer_id", "must equal reviewer_id"));
    }
    if (review.rubric_digest !== result.review_rubric_digest) {
      errors.push(issue("independent_review.rubric_digest", "must equal review_rubric_digest"));
    }
    errors.push(...validateEvidenceRef(review.evidence_ref, "independent_review.evidence_ref"));
    if (isRecord(review.evidence_ref)) {
      const refKey = evidenceKey(review.evidence_ref);
      if (review.evidence_ref.type !== "independent_review") {
        errors.push(issue("independent_review.evidence_ref.type", "must be independent_review"));
      }
      if (!evidenceKeys.has(refKey)) {
        errors.push(issue("independent_review.evidence_ref", `does not appear in evidence (${refKey})`));
      }
    }
    const expectedDimensions = new Map(
      (definition.review_rubric?.dimensions ?? []).map((dimension) => [dimension.id, dimension.weight]),
    );
    const scores = Array.isArray(review.dimension_scores) ? review.dimension_scores : [];
    const seenScores = new Set();
    let weightedScore = 0;
    for (const [index, score] of scores.entries()) {
      if (!isRecord(score) || !expectedDimensions.has(score.dimension_id)) {
        errors.push(issue(`independent_review.dimension_scores[${index}]`, "has an unknown dimension"));
        continue;
      }
      if (seenScores.has(score.dimension_id)) {
        errors.push(issue(`independent_review.dimension_scores[${index}].dimension_id`, "must be unique"));
        continue;
      }
      seenScores.add(score.dimension_id);
      if (typeof score.score_pct !== "number" || !Number.isFinite(score.score_pct) ||
          score.score_pct < 0 || score.score_pct > 100) {
        errors.push(issue(`independent_review.dimension_scores[${index}].score_pct`, "must be between 0 and 100"));
      } else {
        weightedScore += score.score_pct * expectedDimensions.get(score.dimension_id);
      }
    }
    for (const dimensionId of expectedDimensions.keys()) {
      if (!seenScores.has(dimensionId)) {
        errors.push(issue("independent_review.dimension_scores", `missing ${dimensionId}`));
      }
    }
    if (!Array.isArray(review.critical_failures) ||
        review.critical_failures.some((failure) => !nonEmptyString(failure))) {
      errors.push(issue("independent_review.critical_failures", "must be an array of non-empty strings"));
    }
    if (typeof review.correctness_pct !== "number" ||
        Math.abs(weightedScore - review.correctness_pct) > 0.01) {
      errors.push(issue(
        "independent_review.correctness_pct",
        `must equal weighted dimension score ${weightedScore.toFixed(2)}`,
      ));
    }
    const measuredCorrectness = measurements.correctness_pct?.value;
    if (typeof measuredCorrectness === "number" &&
        Math.abs(measuredCorrectness - review.correctness_pct) > 0.01) {
      errors.push(issue(
        "measurements.correctness_pct.value",
        "must equal independent_review.correctness_pct",
      ));
    }
    const expectedReviewStatus = weightedScore >= (definition.review_rubric?.passing_score_pct ?? 101) &&
      Array.isArray(review.critical_failures) && review.critical_failures.length === 0
      ? "passed"
      : "failed";
    if (outcome?.review_status !== expectedReviewStatus) {
      errors.push(issue(
        "outcome.review_status",
        `must be ${expectedReviewStatus} for the independent review evidence`,
      ));
    }
  }

  if (result.arm === "company_os") {
    const companyOs = result.company_os;
    if (!isRecord(companyOs)) {
      errors.push(issue("company_os", "is required for company_os results"));
    } else {
      for (const field of ["company_id", "task_id", "run_id"]) {
        if (!nonEmptyString(companyOs[field])) errors.push(issue(`company_os.${field}`, "is required"));
      }
      if (companyOs.run_id !== result.run_id) errors.push(issue("company_os.run_id", "must equal run_id"));
      if (!Array.isArray(companyOs.receipt_ids) || companyOs.receipt_ids.length === 0) {
        errors.push(issue("company_os.receipt_ids", "at least one receipt id is required"));
      }
    }
  } else if (result.company_os !== undefined) {
    warnings.push(issue("company_os", "ignored for a non-Company-OS arm"));
  }

  let traceComplete = false;
  if (result.trace !== undefined) {
    if (!Array.isArray(result.trace)) {
      errors.push(issue("trace", "must be an array"));
    } else {
      const seenSteps = new Set();
      for (const [index, entry] of result.trace.entries()) {
        if (!isRecord(entry)) {
          errors.push(issue(`trace[${index}]`, "must be an object"));
          continue;
        }
        if (!TRACE_STEPS.includes(entry.step)) errors.push(issue(`trace[${index}].step`, `unsupported trace step ${String(entry.step)}`));
        if (seenSteps.has(entry.step)) errors.push(issue(`trace[${index}].step`, `duplicate trace step ${entry.step}`));
        seenSteps.add(entry.step);
        errors.push(...validateEvidenceRef(entry.evidence_ref, `trace[${index}].evidence_ref`));
        if (isRecord(entry.evidence_ref) && !evidenceKeys.has(evidenceKey(entry.evidence_ref))) {
          errors.push(issue(`trace[${index}].evidence_ref`, "does not appear in evidence"));
        }
      }
      traceComplete = TRACE_STEPS.every((step) => seenSteps.has(step)) &&
        result.trace.length === TRACE_STEPS.length && errors.length === 0;
      if (!traceComplete) warnings.push(issue("trace", "does not yet contain all six evidence-linked steps"));
    }
  } else if (result.arm === "company_os") {
    warnings.push(issue("trace", "not recorded for this Company OS result"));
  }

  const missingCount = METRIC_IDS.filter((metric) => !Object.prototype.hasOwnProperty.call(measurements, metric)).length;
  const status = errors.length > 0 ? "invalid" : missingCount > 0 ? "partial" : "complete";
  return { errors, warnings, status, traceComplete };
}

function parseJsonLines(text, source) {
  const entries = [];
  const errors = [];
  for (const [index, line] of text.split(/\r?\n/).entries()) {
    if (!line.trim()) continue;
    try {
      entries.push(JSON.parse(line));
    } catch (error) {
      errors.push(issue(`${source}:${index + 1}`, `invalid JSON (${error instanceof Error ? error.message : String(error)})`));
    }
  }
  return { entries, errors };
}

/** Load only JSON/JSONL result files; raw meeting inputs are never read. */
export function loadResults(path) {
  if (!path) return { entries: [], errors: [] };
  const resolved = resolve(path);
  if (!existsSync(resolved)) return { entries: [], errors: [issue("results", `path not found: ${resolved}`)] };
  const stat = lstatSync(resolved);
  const files = stat.isDirectory()
    ? readdirSync(resolved).filter((name) => name.endsWith(".json") || name.endsWith(".jsonl")).sort().map((name) => join(resolved, name))
    : [resolved];
  const entries = [];
  const errors = [];
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    if (file.endsWith(".jsonl")) {
      const parsed = parseJsonLines(text, file);
      entries.push(...parsed.entries);
      errors.push(...parsed.errors);
      continue;
    }
    try {
      const parsed = JSON.parse(text);
      if (Array.isArray(parsed)) entries.push(...parsed);
      else entries.push(parsed);
    } catch (error) {
      errors.push(issue(file, `invalid JSON (${error instanceof Error ? error.message : String(error)})`));
    }
  }
  return { entries, errors };
}

function hasAllMeasurements(result) {
  const measurements = isRecord(result?.measurements) ? result.measurements : {};
  return METRIC_IDS.every((metric) => Object.prototype.hasOwnProperty.call(measurements, metric));
}

function numericValue(result, metric) {
  const value = result?.measurements?.[metric]?.value;
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function formatNumber(value, digits = 1) {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return value.toLocaleString("en-CA", { maximumFractionDigits: digits, minimumFractionDigits: digits });
}

function formatMetricAggregate(metric, aggregate) {
  if (aggregate.count === 0) return "—";
  if (metric === "knowledge_reused_next_run") {
    return `${formatNumber(aggregate.trueRate * 100, 0)}% (n=${aggregate.count})`;
  }
  const digits = metric === "model_tool_cost_usd" ? 2 : 1;
  return `${formatNumber(aggregate.mean, digits)} (n=${aggregate.count})`;
}

function metricAggregate(records, metric) {
  if (metric === "knowledge_reused_next_run") {
    const values = records
      .map((record) => record?.measurements?.[metric]?.value)
      .filter((value) => typeof value === "boolean");
    return {
      count: values.length,
      trueRate: values.length ? values.filter(Boolean).length / values.length : 0,
      mean: null,
    };
  }
  const values = records.map((record) => numericValue(record, metric)).filter((value) => value !== null);
  return {
    count: values.length,
    mean: values.length ? values.reduce((sum, value) => sum + value, 0) / values.length : null,
    trueRate: 0,
  };
}

function operatorEffortAggregate(records, field) {
  const values = records
    .map((record) => record?.operator_effort?.[field])
    .filter((value) => typeof value === "number" && Number.isFinite(value));
  return values.length
    ? { count: values.length, meanMinutes: values.reduce((sum, value) => sum + value, 0) / values.length / 60 }
    : { count: 0, meanMinutes: null };
}

function renderOperatorEffort(definition, aggregate) {
  const fields = [
    ["Setup", "setup_seconds"],
    ["Supervision", "supervision_seconds"],
    ["Correction", "correction_seconds"],
    ["Recovery", "recovery_seconds"],
    ["Review", "review_seconds"],
  ];
  const lines = [
    "## Operator effort breakdown",
    "",
    "Average active minutes per recorded case. The five components must reconcile to the headline human-minutes metric; setup work is not hidden.",
    "",
    "| Arm | Setup | Supervision | Correction | Recovery | Review |",
    "| --- | ---: | ---: | ---: | ---: | ---: |",
  ];
  for (const arm of ARM_IDS) {
    const records = aggregate.arms[arm].usableRecords;
    const values = fields.map(([, field]) => operatorEffortAggregate(records, field));
    lines.push(`| ${armLabel(definition, arm)} | ${values.map((value) => value.count ? `${formatNumber(value.meanMinutes, 1)} (n=${value.count})` : "—").join(" | ")} |`);
  }
  return `${lines.join("\n")}\n`;
}

function statusLabel(status) {
  if (status === "complete") return "complete";
  if (status === "partial") return "partial";
  if (status === "invalid") return "invalid";
  return "pending";
}

function renderCaseState(row) {
  if (!row.result) return "pending";
  const outcome = row.result.outcome ?? {};
  return `${row.status}<br><code>${row.result.execution_mode}</code><br>${outcome.execution_status}/${outcome.deliverable_status}/${outcome.review_status}/${outcome.distribution_status}`;
}

/**
 * Aggregate valid records without letting invalid or unmeasured values turn
 * into a false comparison. Duplicate arm/case records are reported as errors.
 */
export function aggregateResults(definition, rawResults) {
  const errors = [];
  const warnings = [];
  const validated = [];
  const byKey = new Map();
  const caseSet = caseIds(definition);

  for (const [index, result] of rawResults.entries()) {
    const validation = validateResult(result, definition);
    const label = `result[${index}]${nonEmptyString(result?.run_id) ? ` (${result.run_id})` : ""}`;
    errors.push(...validation.errors.map((item) => `${label}: ${item}`));
    warnings.push(...validation.warnings.map((item) => `${label}: ${item}`));
    const key = `${result?.arm ?? "unknown"}:${result?.case_id ?? "unknown"}`;
    if (ARM_IDS.includes(result?.arm) && caseSet.has(result?.case_id)) {
      if (byKey.has(key)) {
        errors.push(`${label}: duplicate arm/case record; existing ${byKey.get(key).run_id}`);
      } else {
        byKey.set(key, result);
      }
    }
    validated.push({ result, validation, index });
  }

  const comparableFields = [
    "input_ref",
    "input_digest",
    "task_brief_digest",
    "review_rubric_digest",
    "reviewer_id",
  ];
  for (const item of definition.cases) {
    const records = ARM_IDS
      .map((arm) => byKey.get(`${arm}:${item.id}`))
      .filter(Boolean);
    for (const field of comparableFields) {
      const values = new Set(records.map((record) => record[field]).filter(nonEmptyString));
      if (values.size > 1) {
        errors.push(`case ${item.id}: ${field} differs across arms`);
      }
    }
  }
  const reviewerIds = new Set(rawResults.map((result) => result?.reviewer_id).filter(nonEmptyString));
  if (reviewerIds.size > 1) {
    errors.push("reviewer_id differs across results; one independent reviewer must score all outputs");
  }
  const rubricDigests = new Set(
    rawResults.map((result) => result?.review_rubric_digest).filter(nonEmptyString),
  );
  if (rubricDigests.size > 1) {
    errors.push("review_rubric_digest differs across results; the frozen rubric must be shared");
  }

  const arms = {};
  for (const arm of ARM_IDS) {
    const rows = definition.cases.map((item) => {
      const result = byKey.get(`${arm}:${item.id}`) ?? null;
      if (!result) return { caseId: item.id, status: "pending", result: null, validation: null };
      const validation = validateResult(result, definition);
      return { caseId: item.id, status: statusLabel(validation.status), result, validation };
    });
    const usableRecords = rows
      .filter((row) => row.result && row.validation?.status !== "invalid")
      .map((row) => row.result);
    const completeRecords = rows
      .filter((row) => row.result && row.validation?.status === "complete" && hasAllMeasurements(row.result))
      .map((row) => row.result);
    arms[arm] = {
      id: arm,
      rows,
      usableRecords,
      completeRecords,
      completeCases: completeRecords.length,
      traceCount: rows.filter((row) => row.validation?.traceComplete).length,
      metrics: Object.fromEntries(METRIC_IDS.map((metric) => [metric, metricAggregate(usableRecords, metric)])),
    };
  }

  const completeTrace = validated.find((entry) =>
    entry.result?.arm === "company_os" && entry.validation.status === "complete" && entry.validation.traceComplete,
  ) ?? null;
  const allArmsComplete = ARM_IDS.every((arm) => arms[arm].completeCases === definition.cases.length);
  const ready = allArmsComplete && !!completeTrace && errors.length === 0;
  return { errors, warnings, arms, completeTrace, allArmsComplete, ready, validated };
}

function armLabel(definition, armId) {
  const arm = definition.arms.find((item) => item.id === armId);
  return arm?.label ?? armId;
}

function renderDelta(left, right, metric) {
  if (left === null || right === null) return "—";
  const delta = right - left;
  const sign = delta > 0 ? "+" : "";
  const digits = metric === "model_tool_cost_usd" ? 2 : 1;
  return `${sign}${formatNumber(delta, digits)}`;
}

function renderBuyerComparison(aggregate) {
  const manual = aggregate.arms.manual;
  const companyOs = aggregate.arms.company_os;
  const rows = [
    ["Correctness", "correctness_pct"],
    ["Cycle time (s)", "cycle_time_seconds"],
    ["Human minutes", "human_minutes"],
    ["Rework rounds", "rework_count"],
    ["Escalations", "escalation_count"],
    ["Model/tool cost (USD)", "model_tool_cost_usd"],
  ];
  return [
    "### Manual versus Company OS",
    "",
    "This delta is shown only after both values are evidence-backed. It is a descriptive comparison, not a causal claim.",
    "",
    "| Metric | Manual average | Company OS average | Company OS − manual |",
    "| --- | ---: | ---: | ---: |",
    ...rows.map(([label, metric]) => {
      const left = manual.metrics[metric];
      const right = companyOs.metrics[metric];
      const leftValue = left.count ? left.mean : null;
      const rightValue = right.count ? right.mean : null;
      return `| ${label} | ${formatMetricAggregate(metric, left)} | ${formatMetricAggregate(metric, right)} | ${renderDelta(leftValue, rightValue, metric)} |`;
    }),
    "",
  ].join("\n");
}

export function renderTrace(completeTrace) {
  if (!completeTrace) {
    return [
      "### Complete Company OS trace",
      "",
      "**Not recorded.** Attach one complete Company OS result with all six evidence-linked steps before using this as a customer proof.",
      "",
      "Required path: `real input → assigned agent and task → company memory and tools → approval or escalation → verified result → reusable memory/skill`.",
      "",
    ].join("\n");
  }
  const result = completeTrace.result;
  const byStep = new Map(result.trace.map((entry) => [entry.step, entry]));
  const lines = TRACE_STEPS.map((step) => {
    const entry = byStep.get(step);
    const ref = entry?.evidence_ref;
    return `1. **${step}** — ${entry?.label ?? "evidence linked"} (${ref.type}:${ref.id})`;
  });
  return [
    "### Complete Company OS trace",
    "",
    `Case \`${result.case_id}\`, task \`${result.company_os.task_id}\`, run \`${result.company_os.run_id}\`.`,
    "",
    ...lines,
    "",
    "Only the evidence references are rendered here; raw meeting content stays in the private result store.",
    "",
  ].join("\n");
}

export function renderScorecard(definition, aggregate, { generatedAt = null, resultsPath = null } = {}) {
  const generated = generatedAt ?? new Date().toISOString();
  const totalCases = definition.cases.length;
  const status = aggregate.ready
    ? "READY_FOR_BUYER_REVIEW"
    : "NOT_READY";
  const statusDetail = aggregate.ready
    ? `All ${totalCases} cases are complete in all three arms and one complete Company OS trace is present.`
    : `The three-arm scorecard is not complete: every arm needs ${totalCases} measured cases and one evidence-linked Company OS trace.`;

  const lines = [
    `# Gestion Velora lighthouse — ${definition.workflow.title}`,
    "",
    `> ${definition.promise}`,
    "",
    `**Status: ${status}.** ${statusDetail}`,
    `Generated: ${generated}.${resultsPath ? ` Results source: \`${resultsPath}\`.` : ""}`,
    "",
    "This is a measurement artifact, not a claim of savings. Missing values remain `—`; the generator never substitutes zero, estimates, or a model judgment for evidence.",
    "",
    "## Scorecard",
    "",
    "| Arm | Complete cases | Correctness | Cycle time | Human minutes | Rework | Escalations | Model/tool cost | Knowledge reused |",
    "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
  ];
  for (const arm of ARM_IDS) {
    const summary = aggregate.arms[arm];
    lines.push(`| ${armLabel(definition, arm)} | ${summary.completeCases}/${totalCases} | ${formatMetricAggregate("correctness_pct", summary.metrics.correctness_pct)} | ${formatMetricAggregate("cycle_time_seconds", summary.metrics.cycle_time_seconds)} | ${formatMetricAggregate("human_minutes", summary.metrics.human_minutes)} | ${formatMetricAggregate("rework_count", summary.metrics.rework_count)} | ${formatMetricAggregate("escalation_count", summary.metrics.escalation_count)} | ${formatMetricAggregate("model_tool_cost_usd", summary.metrics.model_tool_cost_usd)} | ${formatMetricAggregate("knowledge_reused_next_run", summary.metrics.knowledge_reused_next_run)} |`);
  }
  lines.push("", renderOperatorEffort(definition, aggregate), "");
  lines.push(
    "",
    "## Case coverage",
    "",
    "The input, prompt, review rubric, and case order are held constant across arms.",
    "",
    "| Case | Manual | Model-only | Company OS |",
    "| --- | --- | --- | --- |",
  );
  for (const item of definition.cases) {
    lines.push(`| ${item.id} — ${item.title} | ${renderCaseState(aggregate.arms.manual.rows.find((row) => row.caseId === item.id))} | ${renderCaseState(aggregate.arms.model_only.rows.find((row) => row.caseId === item.id))} | ${renderCaseState(aggregate.arms.company_os.rows.find((row) => row.caseId === item.id))} |`);
  }
  lines.push("", renderTrace(aggregate.completeTrace), "");

  if (aggregate.ready) lines.push(renderBuyerComparison(aggregate));
  else lines.push(
    "### Buyer readout",
    "",
    "No buyer-facing performance claim is emitted yet. Complete the 30 comparable case results, blind independent review, timing/time logs, rework/escalation evidence, cost receipts, and one full Company OS trace first.",
    "",
  );

  lines.push(
    "## Evidence gate",
    "",
    "- Correctness comes from an independent blind review, not the executing model.",
    "- Each review records the frozen rubric digest, per-dimension scores, critical failures, and the weighted total.",
    "- Cycle time and human minutes come from timing and active-time records using the shared start/end boundary.",
    "- Human minutes reconcile to setup, supervision, correction, recovery, and review time; runner setup is not counted as product savings.",
    "- Execution mode and execution/deliverable/review/distribution states are rendered separately for every case.",
    "- Rework, escalation, cost, and knowledge reuse each point to a task, run, receipt, log, memory, or skill reference.",
    "- Company OS results include the tenant-bound task, run, and receipt IDs; consequential actions remain approval-gated.",
    "- The first case may mark knowledge reuse as `not_applicable`; later cases must provide evidence of actual reuse.",
    "",
    "Replay after collecting private result records:",
    "",
    "```bash",
    "node scripts/gestion-velora-lighthouse.mjs \\",
    "  --results /path/to/private/gestion-velora-lighthouse-results \\",
    "  --out /path/to/scorecard.md",
    "```",
    "",
    "Definition: `packs/gestion-velora-property-management/lighthouse/board-minutes-lighthouse.v1.json`.",
    "",
  );
  return lines.join("\n");
}

function usage() {
  return [
    "Usage: node scripts/gestion-velora-lighthouse.mjs [options]",
    "",
    "  --definition PATH  benchmark definition (default: Velora board-minutes definition)",
    "  --results PATH     private .json/.jsonl result file or directory",
    "  --out PATH         write the Markdown scorecard to PATH",
    "  --require-ready    exit 1 when evidence is valid but the scorecard is NOT_READY",
    "  --validate         validate the definition only",
    "  --help             show this help",
  ].join("\n");
}

export function main(argv = process.argv.slice(2), io = {}) {
  const stdout = io.stdout ?? process.stdout;
  const stderr = io.stderr ?? process.stderr;
  let definitionPath = DEFAULT_DEFINITION_PATH;
  let resultsPath = null;
  let outPath = null;
  let validateOnly = false;
  let requireReady = false;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--help") {
      stdout.write(`${usage()}\n`);
      return 0;
    }
    if (arg === "--validate") {
      validateOnly = true;
      continue;
    }
    if (arg === "--require-ready") {
      requireReady = true;
      continue;
    }
    if (["--definition", "--results", "--out"].includes(arg)) {
      const value = argv[index + 1];
      if (!nonEmptyString(value)) {
        stderr.write(`${arg} requires a path\n`);
        return 2;
      }
      if (arg === "--definition") definitionPath = value;
      if (arg === "--results") resultsPath = value;
      if (arg === "--out") outPath = value;
      index += 1;
      continue;
    }
    stderr.write(`Unknown argument: ${arg}\n${usage()}\n`);
    return 2;
  }

  if (validateOnly && requireReady) {
    stderr.write("cannot combine --validate with --require-ready\n");
    return 2;
  }

  let definition;
  try {
    definition = loadDefinition(definitionPath);
  } catch (error) {
    stderr.write(`Could not read definition: ${error instanceof Error ? error.message : String(error)}\n`);
    return 2;
  }
  const definitionValidation = validateDefinition(definition);
  if (definitionValidation.errors.length) {
    stderr.write(`Definition invalid:\n${definitionValidation.errors.map((item) => `- ${item}`).join("\n")}\n`);
    return 2;
  }
  if (validateOnly) {
    stdout.write(`Definition valid: ${definition.id} v${definition.version}; ${definition.cases.length} cases; ${ARM_IDS.length} arms.\n`);
    return 0;
  }

  const loaded = loadResults(resultsPath);
  const aggregate = aggregateResults(definition, loaded.entries);
  const report = renderScorecard(definition, aggregate, { resultsPath });
  if (outPath) {
    writeFileSync(resolve(outPath), report, "utf8");
    stdout.write(`Wrote ${resolve(outPath)}\n`);
  } else {
    stdout.write(`${report}\n`);
  }
  const allErrors = [...loaded.errors, ...aggregate.errors];
  if (allErrors.length) {
    stderr.write(`Evidence input has ${allErrors.length} error(s); report remains NOT_READY until corrected:\n${allErrors.map((item) => `- ${item}`).join("\n")}\n`);
    return 2;
  }
  if (requireReady && !aggregate.ready) {
    stderr.write("Lighthouse evidence is NOT_READY: complete all three arms and the required Company OS trace.\n");
    return 1;
  }
  return 0;
}

const invokedPath = process.argv[1] ? resolve(process.argv[1]) : "";
if (invokedPath === resolve(fileURLToPath(import.meta.url))) {
  process.exitCode = main();
}
