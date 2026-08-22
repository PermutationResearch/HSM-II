/**
 * Presentation model for the Scenario Lab workflow-economics report and
 * comparison surface (bead hsm-scenario-lab-workflow-economics-6jr.9).
 *
 * Authority boundary: every number here is copied verbatim from the persisted
 * deterministic calculator receipt. This module never computes an economic
 * quantity, never coerces an unknown value to zero, and never rounds. The only
 * arithmetic is exact scaled-integer comparison used to say whether two runs
 * report the same value — never to produce a new reported value.
 *
 * Determinism: freshness is measured against the run's own `calculated_at`, so
 * the model is a pure function of persisted data and renders identically on the
 * server and the client. Wall-clock report age is opt-in via `nowIso`.
 */

import {
  isBooleanValue,
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

function readKnownValue<const Entries extends object>(
  entries: Entries,
  key: PropertyKey,
): Entries[keyof Entries] | undefined {
  if (!Object.hasOwn(entries, key)) return undefined;

  // SAFETY: Object.hasOwn established that key is an own key of entries.
  return entries[key as keyof Entries];
}

export type EvidenceState =
  | "observed"
  | "operator_supplied"
  | "estimated"
  | "derived"
  | "unknown";

export type CompletenessGrade =
  | "complete_observed"
  | "complete_with_assumptions"
  | "partial"
  | "insufficient";

export type EconomicsRunStatus = "completed" | "needs_input" | "refused";

function isEconomicsRunStatus(value: JsonValue | undefined): value is EconomicsRunStatus {
  return isStringValue(value) &&
    (value === "completed" || value === "needs_input" || value === "refused");
}

export type ValueView =
  /** Exact decimal string as persisted by the calculator. */
  | { kind: "known"; decimal: string }
  /** Explicitly unknown. Never rendered as 0. */
  | { kind: "unknown"; reason: string; detail: string };

export type UnitView = { label: string; kind: string };

export type InputRow = {
  metric: string;
  metricLabel: string;
  value: ValueView;
  unit: UnitView;
  state: EvidenceState;
  stateLabel: string;
  confidence: string;
  sourceType: string;
  sourceId: string;
  asOf: string;
  /** Seconds between this evidence's `as_of` and the run's `calculated_at`. */
  lagSecondsAtCalculation: number | null;
};

export type OutputRow = {
  metric: string;
  metricLabel: string;
  value: ValueView;
  unit: UnitView;
  explanation: string;
  formulaVersion: string;
  roundingPolicy: string;
  inputSourceIds: string[];
};

export type BandCoordinate = {
  axisKey: string;
  dimension: string;
  pointKey: string;
  band: string;
  bandLabel: string;
  axisValue: string;
  unit: UnitView;
  discontinuous: boolean;
};

/**
 * One row per evaluated sensitivity cell. A two-way grid cell keeps both of
 * its coordinates in one row so its value is never misread as a one-axis
 * result.
 */
export type BandRow = {
  cellKey: string;
  coordinates: BandCoordinate[];
  completeness: CompletenessGrade;
  completenessLabel: string;
  failures: string[];
  failureLabels: string[];
  /** Exact value of the focus output metric in this cell's own receipt. */
  focusValue: ValueView | null;
  /** The focus output's own unit — never the axis unit. */
  focusUnit: UnitView | null;
};

export type ThresholdRow = {
  axisKey: string;
  dimension: string;
  failure: string;
  failureLabel: string;
  status: string;
  statusLabel: string;
  detail: string;
};

export type CitationRow = {
  sourceType: string;
  sourceId: string;
  digest: string | null;
  asOf: string;
  lagSecondsAtCalculation: number | null;
};

export type RefusalView = { code: string; detail: string };

export type EconomicsReportView = {
  status: EconomicsRunStatus;
  statusLabel: string;
  method: string;
  formulaVersion: string;
  contractVersion: string;
  reportingCurrency: string;
  currencyScale: string;
  workflowKey: string;
  workflowVersion: string;
  scenarioKey: string;
  completeness: CompletenessGrade;
  completenessLabel: string;
  /** True when the reader must not treat the figures as a full picture. */
  partial: boolean;
  observationAsOf: string | null;
  calculatedAt: string | null;
  evidenceSnapshotId: string | null;
  evidenceSnapshotDigest: string;
  reportDigest: string;
  calculatorInputDigest: string | null;
  calculatorOutputDigest: string | null;
  sensitivityOutputDigest: string | null;
  inputs: InputRow[];
  outputs: OutputRow[];
  /** Break-even and payback outputs, surfaced separately from the cost stack. */
  breakEven: OutputRow[];
  missingMetrics: string[];
  missingMetricLabels: string[];
  assumptionMetrics: string[];
  assumptionMetricLabels: string[];
  refusals: RefusalView[];
  bands: BandRow[];
  thresholds: ThresholdRow[];
  sensitivityTermination: { code: string; label: string; detail: string } | null;
  /** True when the grid was cancelled, so bands cover only part of the space. */
  sensitivityPartial: boolean;
  citations: CitationRow[];
  /** Oldest cited-source lag at calculation time, in seconds. */
  stalestSourceLagSeconds: number | null;
};

export type ComparisonIncompatibility = {
  field: string;
  left: string;
  right: string;
  reason: string;
};

export type ComparisonRow = {
  metric: string;
  metricLabel: string;
  left: ValueView;
  right: ValueView;
  unit: UnitView;
  /** Direction only — never a computed magnitude. */
  relation: "same" | "increased" | "decreased" | "indeterminate";
  relationLabel: string;
};

export type ComparisonView =
  | { comparable: false; blockers: ComparisonIncompatibility[] }
  | {
      comparable: true;
      rows: ComparisonRow[];
      /** Non-blocking differences the reader still must see. */
      caveats: ComparisonIncompatibility[];
    };

function isCompletenessGrade(value: JsonValue | undefined): value is CompletenessGrade {
  return (
    isStringValue(value) &&
    (value === "complete_observed" ||
      value === "complete_with_assumptions" ||
      value === "partial" ||
      value === "insufficient")
  );
}

const METRIC_LABELS = {
  workflow_volume: "Workflow volume",
  customer_value_per_workflow: "Customer value per workflow",
  variable_cost_per_workflow: "Variable cost per workflow",
  fixed_cost_per_window: "Fixed cost per window",
  active_human_review_seconds_per_workflow: "Active human review per workflow",
  loaded_human_labor_cost_per_hour: "Loaded human labor cost per hour",
  approval_queue_latency_seconds_per_workflow: "Approval queue latency per workflow",
  procurement_event_count: "Procurement events",
  revenue_or_value: "Revenue or value",
  base_variable_cost_per_workflow: "Base variable cost per workflow",
  active_human_cost_per_workflow: "Active human cost per workflow",
  active_human_cost_total: "Active human cost total",
  fully_loaded_variable_cost_per_workflow: "Fully loaded variable cost per workflow",
  variable_cost_total: "Variable cost total",
  fixed_cost_total: "Fixed cost total",
  total_cost: "Total cost",
  cost_per_attempted_workflow: "Cost per attempted workflow",
  cost_per_terminal_workflow: "Cost per terminal workflow",
  cost_per_successful_workflow: "Cost per successful workflow",
  customer_value_per_successful_workflow: "Customer value per successful workflow",
  contribution_per_workflow: "Contribution per workflow",
  contribution_total: "Contribution total",
  operating_surplus: "Operating surplus",
  gross_margin_ratio: "Gross margin ratio",
  break_even_price: "Break-even price",
  break_even_volume: "Break-even volume",
  payback_seconds: "Payback period",
} satisfies Record<string, string>;

const BREAK_EVEN_METRICS = new Set(["break_even_price", "break_even_volume", "payback_seconds"]);

const EVIDENCE_STATE_LABELS = {
  observed: "Observed",
  operator_supplied: "Operator supplied",
  estimated: "Estimated",
  derived: "Derived",
  unknown: "Unknown",
} satisfies Record<EvidenceState, string>;

const UNKNOWN_REASON_LABELS = {
  not_observed: "not observed",
  not_settled: "not settled",
  not_allocated: "not allocated",
  withheld: "withheld",
  not_applicable: "not applicable",
} satisfies Record<string, string>;

const COMPLETENESS_LABELS = {
  complete_observed: "Complete — all inputs observed",
  complete_with_assumptions: "Complete — includes assumptions",
  partial: "Partial — some inputs unknown",
  insufficient: "Insufficient — cannot be calculated",
} satisfies Record<CompletenessGrade, string>;

const STATUS_LABELS = {
  completed: "Calculated",
  needs_input: "Needs input",
  refused: "Refused",
} satisfies Record<EconomicsRunStatus, string>;

const BAND_LABELS = {
  low: "Low",
  base: "Base",
  high: "High",
  custom: "Custom",
} satisfies Record<string, string>;

const FAILURE_LABELS = {
  contribution_non_positive: "Contribution not positive",
  margin_below_target: "Margin below target",
  payback_beyond_target: "Payback beyond target",
  review_capacity_exceeded: "Review capacity exceeded",
  evidence_completeness_below_policy: "Evidence completeness below policy",
  procurement_delay_beyond_limit: "Procurement delay beyond limit",
} satisfies Record<string, string>;

const THRESHOLD_LABELS = {
  crossed: "Threshold crossed",
  discontinuous: "Discontinuous boundary",
  non_monotonic: "Non-monotonic — no single threshold",
  always_fail: "Fails across the whole axis",
  never_fail: "Never fails on this axis",
  incomplete: "Incomplete — evidence insufficient",
  not_applicable_two_way: "Not applicable to a two-way grid",
} satisfies Record<string, string>;

const REFUSAL_LABELS = {
  company_mismatch: "The contract names a different company than the request.",
  snapshot_not_found: "The cited evidence snapshot does not exist.",
  snapshot_digest_mismatch: "The evidence snapshot digest does not match the cited snapshot.",
  missing_evidence: "Required evidence metrics are missing.",
  contract: "The workflow economics contract was rejected.",
  calculator: "The deterministic calculator refused the inputs.",
  sensitivity: "The sensitivity grid was refused.",
} satisfies Record<string, string>;

function isRecord(input: JsonValue | undefined): input is JsonObject {
  return isRecordValue(input);
}

function str(input: JsonValue | undefined, fallback = ""): string {
  return isStringValue(input) ? input : fallback;
}

function list(input: JsonValue | undefined): JsonValue[] {
  return Array.isArray(input) ? input : [];
}

function titleize(snake: string): string {
  if (!snake) return "";
  const spaced = snake.replace(/_/g, " ");
  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
}

function metricLabel(metric: string): string {
  // Some backend refusal paths persist metric names in PascalCase (Rust Debug
  // formatting); normalize so the human label is still found.
  const normalized = metric.includes("_")
    ? metric
    : metric.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase();
  return readKnownValue(METRIC_LABELS, metric) ?? readKnownValue(METRIC_LABELS, normalized) ?? titleize(normalized);
}

function readValue(input: JsonValue | undefined): ValueView {
  const obj = isRecord(input) ? input : {};
  const state = str(obj.state);
  if (state === "known") {
    const decimal = str(obj.decimal);
    // A "known" value with no decimal must not render as an innocuous blank.
    if (!decimal) {
      return { kind: "unknown", reason: "invalid", detail: "known value has no decimal" };
    }
    return { kind: "known", decimal };
  }
  const reason = str(obj.reason, "not_observed");
  return {
    kind: "unknown",
    reason,
    detail: str(obj.detail) || (readKnownValue(UNKNOWN_REASON_LABELS, reason) ?? titleize(reason)),
  };
}

function readUnit(input: JsonValue | undefined): UnitView {
  const obj = isRecord(input) ? input : {};
  const kind = str(obj.kind, "unknown");
  if (kind === "money") return { kind, label: str(obj.currency, "money") };
  if (kind === "count") return { kind, label: str(obj.entity, "count") };
  if (kind === "seconds") return { kind, label: "seconds" };
  if (kind === "ratio") return { kind, label: "ratio" };
  return { kind, label: kind };
}

function evidenceState(value: ValueView, provenance: string): EvidenceState {
  if (value.kind === "unknown") return "unknown";
  if (
    provenance === "observed" ||
    provenance === "operator_supplied" ||
    provenance === "estimated" ||
    provenance === "derived"
  ) {
    return provenance;
  }
  return "unknown";
}

function lagSeconds(asOf: string, calculatedAt: string | null): number | null {
  if (!asOf || !calculatedAt) return null;
  const from = Date.parse(asOf);
  const to = Date.parse(calculatedAt);
  if (Number.isNaN(from) || Number.isNaN(to)) return null;
  return Math.round((to - from) / 1000);
}

/**
 * Parses a canonical base-10 decimal into an exact scaled integer so two
 * persisted values can be compared without floating point. Returns null for
 * anything non-canonical rather than guessing.
 */
function exactScaled(decimal: string): { value: bigint; scale: number } | null {
  if (!/^-?\d+(\.\d+)?$/.test(decimal)) return null;
  const negative = decimal.startsWith("-");
  const unsigned = negative ? decimal.slice(1) : decimal;
  const [whole, fraction = ""] = unsigned.split(".");
  const digits = `${whole}${fraction}`;
  if (!/^\d+$/.test(digits)) return null;
  const magnitude = BigInt(digits);
  return { value: negative ? -magnitude : magnitude, scale: fraction.length };
}

function compareExact(left: string, right: string): -1 | 0 | 1 | null {
  const a = exactScaled(left);
  const b = exactScaled(right);
  if (!a || !b) return null;
  const scale = Math.max(a.scale, b.scale);
  const lift = (input: { value: bigint; scale: number }) =>
    input.value * 10n ** BigInt(scale - input.scale);
  const av = lift(a);
  const bv = lift(b);
  if (av === bv) return 0;
  return av < bv ? -1 : 1;
}

function readRefusal(input: JsonValue | undefined): RefusalView {
  const obj = isRecord(input) ? input : {};
  const code = str(obj.code, "unknown");
  const base = readKnownValue(REFUSAL_LABELS, code) ?? titleize(code);
  const metrics = list(obj.metrics)
    .map((metric) => metricLabel(str(metric)))
    .filter(Boolean);
  const nested = isRecord(obj.refusal) ? str(obj.refusal.code) : "";
  const parts = [base];
  if (metrics.length) parts.push(`Missing: ${metrics.join(", ")}.`);
  if (nested) parts.push(`Code: ${nested}.`);
  return { code, detail: parts.join(" ") };
}

function thresholdRow(input: JsonValue | undefined): ThresholdRow | null {
  const obj = isRecord(input) ? input : null;
  if (!obj) return null;
  const rawStatus = obj.status;
  let status = "";
  let detail = "";
  if (isStringValue(rawStatus)) {
    status = rawStatus;
  } else if (isRecord(rawStatus)) {
    const [key] = Object.keys(rawStatus);
    status = key ?? "";
    const selected = rawStatus[status];
    const body = isRecord(selected) ? selected : {};
    const left = str(body.left_value);
    const right = str(body.right_value);
    if (left || right) {
      const leftFailed = isBooleanValue(body.left_failed) && body.left_failed ? " (fails)" : "";
      const rightFailed = isBooleanValue(body.right_failed) && body.right_failed ? " (fails)" : "";
      detail = `Between ${left}${leftFailed} and ${right}${rightFailed}.`;
    }
  }
  const failure = str(obj.failure);
  return {
    axisKey: str(obj.axis_key),
    dimension: str(obj.dimension),
    failure,
    failureLabel: readKnownValue(FAILURE_LABELS, failure) ?? titleize(failure),
    status,
    statusLabel: readKnownValue(THRESHOLD_LABELS, status) ?? titleize(status),
    detail,
  };
}

function focusOutput(
  receipt: JsonValue | undefined,
  focusMetric: string,
): { value: ValueView; unit: UnitView } | null {
  const outputs = list(isRecord(receipt) ? receipt.outputs : null);
  for (const output of outputs) {
    if (!isRecord(output)) continue;
    if (str(output.metric) === focusMetric) {
      // The unit must be the output's own unit; an axis unit would mislabel it.
      return { value: readValue(output.value), unit: readUnit(output.unit) };
    }
  }
  return null;
}

/**
 * Reads a persisted scenario-run proof into the economics report view, or
 * returns null when the run is not a workflow-economics run. Returning null
 * keeps the generic Scenario Lab proof view authoritative for other methods
 * instead of rendering an empty economics report.
 */
export function readEconomicsReport(
  proof: JsonValue | undefined,
  options: { focusMetric?: string; companyId?: string } = {},
): EconomicsReportView | null {
  const proofObj = isRecord(proof) ? proof : null;
  if (!proofObj) return null;
  const analysis = isRecord(proofObj.authoritative_calculation)
    ? proofObj.authoritative_calculation
    : null;
  if (!analysis) return null;
  if (str(analysis.method) !== "workflow_economics") return null;

  const focusMetric = options.focusMetric ?? "contribution_per_workflow";
  const specification = isRecord(analysis.specification) ? analysis.specification : {};
  const contract = isRecord(specification.contract) ? specification.contract : {};
  const identity = isRecord(contract.identity) ? contract.identity : {};

  // Tenancy defense-in-depth: refuse to read a proof whose contract names a
  // different company than the caller's active workspace.
  if (options.companyId) {
    const contractCompany = str(identity.company_id);
    if (contractCompany && contractCompany !== options.companyId) return null;
  }
  const observation = isRecord(contract.observation) ? contract.observation : {};
  const receipt = isRecord(analysis.calculator) ? analysis.calculator : null;
  const sensitivity = isRecord(analysis.sensitivity) ? analysis.sensitivity : null;

  const calculatedAt = receipt ? str(receipt.calculated_at) || null : null;
  const observationAsOf = str(observation.as_of) || null;

  const status = isEconomicsRunStatus(analysis.status) ? analysis.status : "refused";
  const completeness = isCompletenessGrade(analysis.completeness)
    ? analysis.completeness
    : "insufficient";

  const inputs: InputRow[] = list(contract.inputs)
    .filter(isRecord)
    .map((input) => {
      const value = readValue(input.value);
      const source = isRecord(input.source) ? input.source : {};
      const provenance = str(source.provenance);
      const state = evidenceState(value, provenance);
      const metric = str(input.metric);
      const asOf = str(input.as_of);
      return {
        metric,
        metricLabel: metricLabel(metric),
        value,
        unit: readUnit(input.unit),
        state,
        stateLabel: EVIDENCE_STATE_LABELS[state],
        confidence: str(input.confidence, "unknown"),
        sourceType: str(source.source_type),
        sourceId: str(source.source_id),
        asOf,
        lagSecondsAtCalculation: lagSeconds(asOf, calculatedAt),
      };
    });

  const allOutputs: OutputRow[] = list(receipt?.outputs)
    .filter(isRecord)
    .map((output) => {
      const derivation = isRecord(output.derivation) ? output.derivation : {};
      const metric = str(output.metric);
      return {
        metric,
        metricLabel: metricLabel(metric),
        value: readValue(output.value),
        unit: readUnit(output.unit),
        explanation: str(output.explanation),
        formulaVersion: str(derivation.formula_version),
        roundingPolicy: str(output.rounding_policy),
        inputSourceIds: list(derivation.input_source_ids).map((id) => str(id)).filter(Boolean),
      };
    });

  // One row per cell: a two-way cell keeps both coordinates together so its
  // value cannot be misread as a one-axis result.
  const bands: BandRow[] = [];
  for (const cell of list(sensitivity?.cells)) {
    if (!isRecord(cell)) continue;
    const cellCompleteness = isCompletenessGrade(cell.completeness)
      ? cell.completeness
      : "insufficient";
    const failures = list(cell.failures).map((failure) => str(failure)).filter(Boolean);
    const coordinates: BandCoordinate[] = list(cell.coordinates)
      .filter(isRecord)
      .map((coordinate) => {
        const band = str(coordinate.band);
        return {
          axisKey: str(coordinate.axis_key),
          dimension: str(coordinate.dimension),
          pointKey: str(coordinate.point_key),
          band,
          bandLabel: readKnownValue(BAND_LABELS, band) ?? titleize(band),
          axisValue: str(coordinate.axis_value),
          unit: readUnit(coordinate.unit),
          discontinuous:
            isBooleanValue(coordinate.discontinuous_from_previous) &&
            coordinate.discontinuous_from_previous,
        };
      });
    if (!coordinates.length) continue;
    const focus = focusOutput(cell.receipt, focusMetric);
    bands.push({
      cellKey:
        str(cell.calculator_output_digest) ||
        coordinates.map((coordinate) => `${coordinate.axisKey}:${coordinate.pointKey}`).join("|"),
      coordinates,
      completeness: cellCompleteness,
      completenessLabel: COMPLETENESS_LABELS[cellCompleteness],
      failures,
      failureLabels: failures.map((failure) => readKnownValue(FAILURE_LABELS, failure) ?? titleize(failure)),
      focusValue: focus?.value ?? null,
      focusUnit: focus?.unit ?? null,
    });
  }

  const thresholds = list(sensitivity?.thresholds)
    .map(thresholdRow)
    .filter((row): row is ThresholdRow => row !== null);

  let termination: EconomicsReportView["sensitivityTermination"] = null;
  let sensitivityPartial = false;
  const rawTermination = sensitivity?.termination;
  if (isStringValue(rawTermination)) {
    termination = { code: rawTermination, label: titleize(rawTermination), detail: "" };
  } else if (isRecord(rawTermination)) {
    const [key] = Object.keys(rawTermination);
    const selected = key ? rawTermination[key] : undefined;
    const body = isRecord(selected) ? selected : {};
    const evaluated = isNumberValue(body.evaluated_cells) ? body.evaluated_cells : null;
    const total = isNumberValue(body.total_cells) ? body.total_cells : null;
    sensitivityPartial = key === "cancelled";
    termination = {
      code: str(key),
      label: key === "cancelled" ? "Cancelled before the grid completed" : titleize(str(key)),
      detail:
        evaluated !== null && total !== null
          ? `Evaluated ${evaluated} of ${total} cells; the remaining cells were never calculated.`
          : "",
    };
  }

  const citations: CitationRow[] = list(analysis.citations)
    .filter(isRecord)
    .map((citation) => {
      const asOf = str(citation.as_of);
      return {
        sourceType: str(citation.source_type),
        sourceId: str(citation.source_id),
        digest: str(citation.digest) || null,
        asOf,
        lagSecondsAtCalculation: lagSeconds(asOf, calculatedAt),
      };
    });

  const lags = citations
    .map((citation) => citation.lagSecondsAtCalculation)
    .filter((lag): lag is number => lag !== null);

  const missingInputs = inputs.filter((input) => input.value.kind === "unknown");
  const assumptionInputs = inputs.filter(
    (input) => input.state === "estimated" || input.state === "operator_supplied",
  );

  return {
    status,
    statusLabel: STATUS_LABELS[status],
    method: str(analysis.method),
    formulaVersion: str(analysis.formula_version),
    contractVersion: str(contract.contract_version),
    reportingCurrency: str(contract.reporting_currency) || str(receipt?.reporting_currency),
    currencyScale: isNumberValue(specification.currency_scale)
      ? String(specification.currency_scale)
      : "",
    workflowKey: str(identity.workflow_key) || str(receipt?.workflow_key),
    workflowVersion: str(identity.workflow_version) || str(receipt?.workflow_version),
    scenarioKey: str(receipt?.scenario_key) || str(sensitivity?.scenario_key),
    completeness,
    completenessLabel: COMPLETENESS_LABELS[completeness],
    partial: completeness === "partial" || completeness === "insufficient",
    observationAsOf,
    calculatedAt,
    evidenceSnapshotId: str(analysis.evidence_snapshot_id) || null,
    evidenceSnapshotDigest: str(analysis.evidence_snapshot_digest),
    reportDigest: str(analysis.report_digest),
    calculatorInputDigest: receipt ? str(receipt.input_digest) || null : null,
    calculatorOutputDigest: receipt ? str(receipt.output_digest) || null : null,
    sensitivityOutputDigest: sensitivity ? str(sensitivity.output_digest) || null : null,
    inputs,
    outputs: allOutputs.filter((output) => !BREAK_EVEN_METRICS.has(output.metric)),
    breakEven: allOutputs.filter((output) => BREAK_EVEN_METRICS.has(output.metric)),
    missingMetrics: missingInputs.map((input) => input.metric),
    missingMetricLabels: missingInputs.map((input) => input.metricLabel),
    assumptionMetrics: assumptionInputs.map((input) => input.metric),
    assumptionMetricLabels: assumptionInputs.map((input) => input.metricLabel),
    refusals: list(analysis.refusals).map(readRefusal),
    bands,
    thresholds,
    sensitivityTermination: termination,
    sensitivityPartial,
    citations,
    stalestSourceLagSeconds: lags.length ? Math.max(...lags) : null,
  };
}

/**
 * Wall-clock age of the report, in seconds, or null when no reference time is
 * supplied. Kept out of `readEconomicsReport` so server and client renders of
 * the report itself are byte-identical.
 */
export function reportAgeSeconds(
  report: EconomicsReportView,
  nowIso: string | null,
): number | null {
  if (!nowIso || !report.calculatedAt) return null;
  return lagSeconds(report.calculatedAt, nowIso);
}

/**
 * Compares two runs only when their formula, contract, currency, and workflow
 * identity agree. Any incompatibility blocks the comparison outright rather
 * than showing numbers that were produced under different rules.
 */
export function compareEconomicsReports(
  left: EconomicsReportView,
  right: EconomicsReportView,
): ComparisonView {
  const blockers: ComparisonIncompatibility[] = [];
  const caveats: ComparisonIncompatibility[] = [];

  const blocking: { field: string; left: string; right: string; reason: string }[] = [
    {
      field: "Formula version",
      left: left.formulaVersion,
      right: right.formulaVersion,
      reason: "Outputs computed by different formula versions are not the same quantity.",
    },
    {
      field: "Contract version",
      left: left.contractVersion,
      right: right.contractVersion,
      reason: "Different contract versions validate and normalize inputs differently.",
    },
    {
      field: "Reporting currency",
      left: left.reportingCurrency,
      right: right.reportingCurrency,
      reason: "Money values in different currencies cannot be compared without a rate.",
    },
    {
      field: "Currency scale",
      left: left.currencyScale,
      right: right.currencyScale,
      reason:
        "Different rounding scales can make identical economics look changed, so the direction would be a rounding artifact.",
    },
    {
      field: "Workflow",
      left: left.workflowKey,
      right: right.workflowKey,
      reason: "The runs describe different workflows.",
    },
    {
      field: "Workflow version",
      left: left.workflowVersion,
      right: right.workflowVersion,
      reason: "The workflow definition changed between the runs.",
    },
  ];
  for (const candidate of blocking) {
    // A missing compatibility field must block: two absences do not prove the
    // runs were produced under the same rules.
    if (!candidate.left || !candidate.right) {
      blockers.push({
        ...candidate,
        left: candidate.left || "not recorded",
        right: candidate.right || "not recorded",
        reason: `${candidate.reason} This field was not recorded on both runs, so compatibility cannot be shown.`,
      });
    } else if (candidate.left !== candidate.right) {
      blockers.push(candidate);
    }
  }

  if (left.status !== "completed" || right.status !== "completed") {
    blockers.push({
      field: "Run status",
      left: left.statusLabel,
      right: right.statusLabel,
      reason: "Only calculated runs carry the outputs a comparison needs.",
    });
  }

  if (blockers.length) return { comparable: false, blockers };

  if (left.evidenceSnapshotDigest !== right.evidenceSnapshotDigest) {
    caveats.push({
      field: "Evidence snapshot",
      left: left.evidenceSnapshotDigest,
      right: right.evidenceSnapshotDigest,
      reason: "The runs read different evidence snapshots, so differences may be data, not policy.",
    });
  }
  if (left.completeness !== right.completeness) {
    caveats.push({
      field: "Completeness",
      left: left.completenessLabel,
      right: right.completenessLabel,
      reason: "The runs do not have equally complete evidence.",
    });
  }
  if (left.scenarioKey !== right.scenarioKey) {
    caveats.push({
      field: "Scenario",
      left: left.scenarioKey,
      right: right.scenarioKey,
      reason: "The runs used different scenario keys.",
    });
  }

  const byMetric = new Map<string, { left?: OutputRow; right?: OutputRow }>();
  for (const output of [...left.outputs, ...left.breakEven]) {
    const pair = byMetric.get(output.metric);
    if (pair) pair.left = output;
    else byMetric.set(output.metric, { left: output });
  }
  for (const output of [...right.outputs, ...right.breakEven]) {
    const pair = byMetric.get(output.metric);
    if (pair) pair.right = output;
    else byMetric.set(output.metric, { right: output });
  }

  const rows: ComparisonRow[] = [];
  for (const [metric, pair] of [...byMetric.entries()].sort(([a], [b]) => a.localeCompare(b))) {
    const unknown: ValueView = {
      kind: "unknown",
      reason: "not_observed",
      detail: "not present in this run",
    };
    const leftValue = pair.left?.value ?? unknown;
    const rightValue = pair.right?.value ?? unknown;
    const unit = pair.left?.unit ?? pair.right?.unit ?? { kind: "unknown", label: "unknown" };
    // A per-output rounding-policy mismatch makes direction a rounding
    // artifact for this metric even when the runs are otherwise compatible.
    const roundingMismatch =
      !!pair.left &&
      !!pair.right &&
      pair.left.roundingPolicy !== pair.right.roundingPolicy;
    let relation: ComparisonRow["relation"] = "indeterminate";
    if (!roundingMismatch && leftValue.kind === "known" && rightValue.kind === "known") {
      const ordering = compareExact(leftValue.decimal, rightValue.decimal);
      if (ordering === 0) relation = "same";
      else if (ordering === -1) relation = "increased";
      else if (ordering === 1) relation = "decreased";
    }
    const relationLabel =
      relation === "same"
        ? "Unchanged"
        : relation === "increased"
          ? "Higher in the newer run"
          : relation === "decreased"
            ? "Lower in the newer run"
            : roundingMismatch
              ? "Not comparable — the runs rounded this metric differently"
              : "Not comparable — a value is unknown";
    rows.push({
      metric,
      metricLabel: metricLabel(metric),
      left: leftValue,
      right: rightValue,
      unit,
      relation,
      relationLabel,
    });
  }

  return { comparable: true, rows, caveats };
}

/** Text a value renders as. Unknown values never degrade to "0" or "-". */
export function valueText(value: ValueView, unit: UnitView): string {
  if (value.kind === "unknown") return `Unknown (${value.detail})`;
  if (unit.kind === "money") return `${value.decimal} ${unit.label}`;
  if (unit.kind === "seconds") return `${value.decimal} seconds`;
  if (unit.kind === "ratio") return value.decimal;
  return `${value.decimal} ${unit.label}`;
}

/**
 * Bar width for a decorative chart, as a percentage of the largest known
 * non-negative value in the row set. Unknown, malformed, and negative values
 * return null so the chart can neither imply a measured zero nor render a
 * negative quantity as a healthy positive bar.
 */
export function barPercent(value: ValueView, rows: ValueView[]): number | null {
  if (value.kind === "unknown") return null;
  const current = exactScaled(value.decimal);
  if (!current || current.value < 0n) return null;
  const magnitudes = rows
    .filter((row): row is { kind: "known"; decimal: string } => row.kind === "known")
    .map((row) => exactScaled(row.decimal))
    .filter(
      (scaled): scaled is { value: bigint; scale: number } =>
        scaled !== null && scaled.value >= 0n,
    );
  if (!magnitudes.length) return null;
  const scale = Math.max(current.scale, ...magnitudes.map((entry) => entry.scale));
  const lift = (entry: { value: bigint; scale: number }) =>
    entry.value * 10n ** BigInt(scale - entry.scale);
  const max = magnitudes.map(lift).reduce((a, b) => (a > b ? a : b), 0n);
  if (max === 0n) return null;
  const ratio = Number((lift(current) * 10000n) / max) / 10000;
  return Math.max(0, Math.min(100, Math.round(ratio * 1000) / 10));
}
