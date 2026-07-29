import assert from "node:assert/strict";
import test from "node:test";

import {
  barPercent,
  compareEconomicsReports,
  readEconomicsReport,
  reportAgeSeconds,
  valueText,
} from "../app/components/workspace/scenario-economics-model.ts";

/**
 * Presentation proof for the Scenario Lab workflow-economics report and
 * comparison surface (bead hsm-scenario-lab-workflow-economics-6jr.9).
 *
 * The fixtures below mirror the persisted proof shape written by
 * src/company_os/scenario_lab/economics.rs — `proof.authoritative_calculation`
 * is the serialized EconomicsAnalysis. Tenancy, authority, and receipt
 * integrity are covered by the Rust live-PostgreSQL tests; these cases pin
 * what the operator is allowed to conclude from the rendered report.
 */

const CALCULATED_AT = "2026-07-20T12:00:00Z";

function input(metric, decimal, unit, sourceId, provenance = "observed") {
  return {
    metric,
    value: decimal === null
      ? { state: "unknown", reason: "not_settled", detail: "spend has not settled" }
      : { state: "known", decimal },
    unit,
    source: {
      provenance,
      source_type: "spend_events",
      source_id: sourceId,
      derivation: null,
    },
    as_of: "2026-07-19T12:00:00Z",
    confidence: "verified",
  };
}

function output(metric, decimal, unit, explanation = "exact deterministic output") {
  return {
    metric,
    value: decimal === null
      ? { state: "unknown", reason: "not_applicable", detail: "denominator is zero" }
      : { state: "known", decimal },
    unit,
    as_of: CALCULATED_AT,
    confidence: "verified",
    derivation: {
      formula_version: "workflow-economics.formula.v1",
      input_digest: "sha256:input",
      input_source_ids: ["spend:1", "value:1"],
    },
    explanation,
    rounding_policy: "half_even_scale_2",
  };
}

const MONEY = { kind: "money", currency: "USD" };
const COUNT = { kind: "count", entity: "workflows" };
const RATIO = { kind: "ratio" };

function proof(overrides = {}) {
  const {
    formulaVersion = "workflow-economics.formula.v1",
    contractVersion = "workflow-economics.contract.v1",
    currency = "USD",
    workflowKey = "invoice-intake",
    workflowVersion = "7",
    status = "completed",
    completeness = "complete_observed",
    outputs = [
      output("contribution_per_workflow", "4.50", MONEY),
      output("total_cost", "550.00", MONEY),
      output("gross_margin_ratio", "0.45", RATIO),
      output("break_even_volume", "122", COUNT),
      output("payback_seconds", "86400", { kind: "seconds" }),
    ],
    inputs = [
      input("workflow_volume", "100", COUNT, "runs:1"),
      input("customer_value_per_workflow", "10.00", MONEY, "value:1"),
      input("variable_cost_per_workflow", "5.50", MONEY, "spend:1"),
    ],
    sensitivity = null,
    refusals = [],
    evidenceSnapshotDigest = "sha256:snapshot-a",
    currencyScale = 2,
  } = overrides;

  return {
    method: "workflow_economics",
    authoritative_calculation: {
      status,
      method: "workflow_economics",
      specification: {
        contract: {
          contract_version: contractVersion,
          formula_version: formulaVersion,
          reporting_currency: currency,
          identity: {
            company_id: "11111111-1111-4111-8111-111111111111",
            workflow_key: workflowKey,
            workflow_version: workflowVersion,
          },
          observation: { as_of: "2026-07-19T23:59:59Z" },
          inputs,
        },
        evidence_snapshot_id: "22222222-2222-4222-8222-222222222222",
        evidence_snapshot_digest: evidenceSnapshotDigest,
        currency_scale: currencyScale,
      },
      evidence_snapshot_id: "22222222-2222-4222-8222-222222222222",
      evidence_snapshot_digest: evidenceSnapshotDigest,
      formula_version: formulaVersion,
      calculator: {
        receipt_version: "workflow-economics.receipt.v1",
        workflow_key: workflowKey,
        workflow_version: workflowVersion,
        scenario_key: "baseline",
        formula_version: formulaVersion,
        input_digest: "sha256:input",
        evidence_snapshot_digest: evidenceSnapshotDigest,
        output_digest: "sha256:output",
        reporting_currency: currency,
        observation_as_of: "2026-07-19T23:59:59Z",
        calculated_at: CALCULATED_AT,
        calculation_authority: "deterministic_engine",
        outputs,
      },
      sensitivity,
      completeness,
      refusals,
      citations: [
        { source_type: "spend_events", source_id: "spend:1", digest: "sha256:a", as_of: "2026-07-19T12:00:00Z" },
        { source_type: "value_ledger", source_id: "value:1", digest: null, as_of: "2026-07-05T12:00:00Z" },
      ],
      report_digest: "sha256:report",
    },
  };
}

test("reads base economics, break-even, and integrity digests straight from the receipt", () => {
  const report = readEconomicsReport(proof());
  assert.ok(report);
  assert.equal(report.statusLabel, "Calculated");
  assert.equal(report.completenessLabel, "Complete — all inputs observed");
  assert.equal(report.partial, false);

  const contribution = report.outputs.find((row) => row.metric === "contribution_per_workflow");
  assert.deepEqual(contribution.value, { kind: "known", decimal: "4.50" });
  assert.equal(contribution.metricLabel, "Contribution per workflow");

  // Break-even and payback are separated from the cost stack so the operator
  // does not read them as another cost line.
  assert.deepEqual(
    report.breakEven.map((row) => row.metric).sort(),
    ["break_even_volume", "payback_seconds"],
  );
  assert.equal(report.outputs.some((row) => row.metric === "break_even_volume"), false);

  assert.equal(report.calculatorOutputDigest, "sha256:output");
  assert.equal(report.reportDigest, "sha256:report");
  assert.equal(report.evidenceSnapshotDigest, "sha256:snapshot-a");
});

test("is not a workflow-economics report unless the proof says so", () => {
  assert.equal(readEconomicsReport(null), null);
  assert.equal(readEconomicsReport({}), null);
  assert.equal(readEconomicsReport({ authoritative_calculation: { method: "monte_carlo" } }), null);
});

test("evidence states stay semantically distinct and unknown never becomes zero", () => {
  const report = readEconomicsReport(
    proof({
      completeness: "partial",
      inputs: [
        input("workflow_volume", "100", COUNT, "runs:1", "observed"),
        input("customer_value_per_workflow", "10.00", MONEY, "value:1", "estimated"),
        input("fixed_cost_per_window", "40.00", MONEY, "ops:1", "operator_supplied"),
        input("variable_cost_per_workflow", null, MONEY, "spend:1", "observed"),
      ],
    }),
  );

  assert.deepEqual(
    report.inputs.map((row) => [row.metric, row.state, row.stateLabel]),
    [
      ["workflow_volume", "observed", "Observed"],
      ["customer_value_per_workflow", "estimated", "Estimated"],
      ["fixed_cost_per_window", "operator_supplied", "Operator supplied"],
      ["variable_cost_per_workflow", "unknown", "Unknown"],
    ],
  );

  // Partial evidence is explicit, and the unknown input is named rather than
  // silently dropped or shown as 0.
  assert.equal(report.partial, true);
  assert.deepEqual(report.missingMetrics, ["variable_cost_per_workflow"]);
  assert.deepEqual(report.assumptionMetrics.sort(), [
    "customer_value_per_workflow",
    "fixed_cost_per_window",
  ]);

  const unknownRow = report.inputs.at(-1);
  const text = valueText(unknownRow.value, unknownRow.unit);
  assert.equal(text, "Unknown (spend has not settled)");
  assert.equal(text.includes("0"), false);
});

test("an undefined calculator output renders as unknown with its reason, not a number", () => {
  const report = readEconomicsReport(
    proof({ outputs: [output("cost_per_successful_workflow", null, MONEY)] }),
  );
  const row = report.outputs[0];
  assert.deepEqual(row.value, {
    kind: "unknown",
    reason: "not_applicable",
    detail: "denominator is zero",
  });
  assert.equal(valueText(row.value, row.unit), "Unknown (denominator is zero)");
});

test("source freshness is measured against the run's own calculation time", () => {
  const report = readEconomicsReport(proof());
  assert.deepEqual(
    report.citations.map((row) => [row.sourceId, row.lagSecondsAtCalculation]),
    [
      ["spend:1", 86_400],
      ["value:1", 1_296_000],
    ],
  );
  // The oldest cited source drives the staleness the operator sees.
  assert.equal(report.stalestSourceLagSeconds, 1_296_000);
  // A digest-less citation is reported as absent, not faked.
  assert.equal(report.citations[1].digest, null);
});

test("wall-clock report age is opt-in so server and client renders match", () => {
  const report = readEconomicsReport(proof());
  assert.equal(reportAgeSeconds(report, null), null);
  assert.equal(reportAgeSeconds(report, "2026-07-21T12:00:00Z"), 86_400);
});

test("refusals are surfaced with their missing metrics named", () => {
  const report = readEconomicsReport(
    proof({
      status: "needs_input",
      completeness: "insufficient",
      outputs: [],
      refusals: [{ code: "missing_evidence", metrics: ["variable_cost_per_workflow"] }],
    }),
  );
  assert.equal(report.statusLabel, "Needs input");
  assert.equal(report.partial, true);
  assert.equal(report.refusals[0].code, "missing_evidence");
  assert.match(report.refusals[0].detail, /Missing: Variable cost per workflow\./);
});

const SENSITIVITY = {
  sensitivity_version: "workflow-economics.sensitivity.v1",
  scenario_key: "baseline",
  band_semantics: "low/base/high",
  axes: [{ axis_key: "volume", dimension: "workflow_volume", points: [] }],
  failure_policy: { completeness: "allow_assumptions" },
  cells: [
    {
      coordinates: [
        {
          axis_key: "volume",
          dimension: "workflow_volume",
          point_key: "low",
          band: "low",
          axis_value: "50",
          unit: COUNT,
          overrides: [],
          procurement_delay_seconds: null,
          discontinuous_from_previous: false,
        },
      ],
      assumptions_digest: "sha256:assume-low",
      calculator_input_digest: "sha256:in-low",
      calculator_output_digest: "sha256:out-low",
      completeness: "complete_observed",
      failures: ["margin_below_target"],
      receipt: { outputs: [output("contribution_per_workflow", "-1.00", MONEY)] },
    },
    {
      coordinates: [
        {
          axis_key: "volume",
          dimension: "workflow_volume",
          point_key: "high",
          band: "high",
          axis_value: "200",
          unit: COUNT,
          overrides: [],
          procurement_delay_seconds: null,
          discontinuous_from_previous: true,
        },
      ],
      assumptions_digest: "sha256:assume-high",
      calculator_input_digest: "sha256:in-high",
      calculator_output_digest: "sha256:out-high",
      completeness: "partial",
      failures: [],
      receipt: { outputs: [output("contribution_per_workflow", "6.25", MONEY)] },
    },
  ],
  thresholds: [
    {
      axis_key: "volume",
      dimension: "workflow_volume",
      failure: "margin_below_target",
      status: { crossed: { left_value: "50", left_failed: true, right_value: "200", right_failed: false } },
    },
    {
      axis_key: "volume",
      dimension: "workflow_volume",
      failure: "review_capacity_exceeded",
      status: "never_fail",
    },
  ],
  termination: { cancelled: { evaluated_cells: 2, total_cells: 9 } },
  input_digest: "sha256:sens-in",
  output_digest: "sha256:sens-out",
};

test("sensitivity bands carry per-cell completeness, failures, and discontinuity", () => {
  const report = readEconomicsReport(proof({ sensitivity: SENSITIVITY }));
  assert.deepEqual(
    report.bands.map((row) => [
      row.coordinates.map((c) => [c.bandLabel, c.axisValue, c.discontinuous]),
      row.completenessLabel,
      row.failureLabels,
    ]),
    [
      [[["Low", "50", false]], "Complete — all inputs observed", ["Margin below target"]],
      [[["High", "200", true]], "Partial — some inputs unknown", []],
    ],
  );
  // The focus metric is read from each cell's own receipt, never interpolated,
  // and carries the OUTPUT's unit (money), never the axis unit (count).
  assert.deepEqual(report.bands.map((row) => row.focusValue.decimal), ["-1.00", "6.25"]);
  assert.deepEqual(report.bands.map((row) => row.focusUnit), [
    { kind: "money", label: "USD" },
    { kind: "money", label: "USD" },
  ]);
  assert.deepEqual(report.bands[0].coordinates[0].unit, { kind: "count", label: "workflows" });
});

test("a two-way grid cell stays one row with both coordinates, never two one-axis rows", () => {
  const twoWay = {
    ...SENSITIVITY,
    cells: [
      {
        coordinates: [
          {
            axis_key: "volume",
            dimension: "workflow_volume",
            point_key: "low",
            band: "low",
            axis_value: "50",
            unit: COUNT,
            overrides: [],
            procurement_delay_seconds: null,
            discontinuous_from_previous: false,
          },
          {
            axis_key: "price",
            dimension: "price",
            point_key: "base",
            band: "base",
            axis_value: "10.00",
            unit: MONEY,
            overrides: [],
            procurement_delay_seconds: null,
            discontinuous_from_previous: false,
          },
        ],
        assumptions_digest: "sha256:assume-joint",
        calculator_input_digest: "sha256:in-joint",
        calculator_output_digest: "sha256:out-joint",
        completeness: "complete_observed",
        failures: ["margin_below_target"],
        receipt: { outputs: [output("contribution_per_workflow", "-1.00", MONEY)] },
      },
    ],
  };
  const report = readEconomicsReport(proof({ sensitivity: twoWay }));
  // The joint value must not appear once per axis as if it were one-way.
  assert.equal(report.bands.length, 1);
  assert.deepEqual(
    report.bands[0].coordinates.map((c) => [c.dimension, c.axisValue]),
    [
      ["workflow_volume", "50"],
      ["price", "10.00"],
    ],
  );
  assert.equal(report.bands[0].focusValue.decimal, "-1.00");
});

test("a cancelled grid is reported as partial coverage instead of a finished sweep", () => {
  const report = readEconomicsReport(proof({ sensitivity: SENSITIVITY }));
  assert.equal(report.sensitivityPartial, true);
  assert.equal(report.sensitivityTermination.label, "Cancelled before the grid completed");
  assert.match(report.sensitivityTermination.detail, /Evaluated 2 of 9 cells/);
});

test("failure thresholds keep every non-crossing verdict legible", () => {
  const report = readEconomicsReport(proof({ sensitivity: SENSITIVITY }));
  assert.deepEqual(
    report.thresholds.map((row) => [row.failureLabel, row.statusLabel, row.detail]),
    [
      ["Margin below target", "Threshold crossed", "Between 50 (fails) and 200."],
      ["Review capacity exceeded", "Never fails on this axis", ""],
    ],
  );
});

test("threshold statuses that are not a single crossing point are named, not blanked", () => {
  const statuses = ["non_monotonic", "always_fail", "incomplete", "not_applicable_two_way"];
  const report = readEconomicsReport(
    proof({
      sensitivity: {
        ...SENSITIVITY,
        thresholds: statuses.map((status) => ({
          axis_key: "volume",
          dimension: "workflow_volume",
          failure: "margin_below_target",
          status,
        })),
      },
    }),
  );
  assert.deepEqual(report.thresholds.map((row) => row.statusLabel), [
    "Non-monotonic — no single threshold",
    "Fails across the whole axis",
    "Incomplete — evidence insufficient",
    "Not applicable to a two-way grid",
  ]);
});

test("comparison refuses runs produced under different rules", () => {
  const base = readEconomicsReport(proof());
  const cases = [
    [proof({ formulaVersion: "workflow-economics.formula.v2" }), "Formula version"],
    [proof({ contractVersion: "workflow-economics.contract.v2" }), "Contract version"],
    [proof({ currency: "EUR" }), "Reporting currency"],
    [proof({ currencyScale: 4 }), "Currency scale"],
    [proof({ workflowKey: "invoice-approval" }), "Workflow"],
    [proof({ workflowVersion: "8" }), "Workflow version"],
  ];
  for (const [candidateProof, field] of cases) {
    const view = compareEconomicsReports(base, readEconomicsReport(candidateProof));
    assert.equal(view.comparable, false, `${field} mismatch must refuse`);
    assert.ok(view.blockers.some((blocker) => blocker.field === field), `${field} must block`);
    assert.equal("rows" in view, false, "an incompatible comparison must not expose rows");
  }
});

test("a compatibility field missing from a run blocks instead of vacuously matching", () => {
  const withoutVersions = proof();
  delete withoutVersions.authoritative_calculation.specification.contract.formula_version;
  withoutVersions.authoritative_calculation.formula_version = "";
  delete withoutVersions.authoritative_calculation.calculator.formula_version;
  const left = readEconomicsReport(withoutVersions);
  const right = readEconomicsReport(withoutVersions);
  const view = compareEconomicsReports(left, right);
  // "" === "" must not count as proof of same-formula compatibility.
  assert.equal(view.comparable, false);
  const blocker = view.blockers.find((entry) => entry.field === "Formula version");
  assert.equal(blocker.left, "not recorded");
  assert.match(blocker.reason, /was not recorded on both runs/);
});

test("a per-metric rounding-policy mismatch is indeterminate, not a direction", () => {
  const left = readEconomicsReport(proof());
  const rightProof = proof();
  rightProof.authoritative_calculation.calculator.outputs =
    rightProof.authoritative_calculation.calculator.outputs.map((entry) =>
      entry.metric === "total_cost" ? { ...entry, rounding_policy: "half_even_scale_4" } : entry,
    );
  const view = compareEconomicsReports(left, readEconomicsReport(rightProof));
  assert.equal(view.comparable, true);
  const row = view.rows.find((entry) => entry.metric === "total_cost");
  assert.equal(row.relation, "indeterminate");
  assert.equal(row.relationLabel, "Not comparable — the runs rounded this metric differently");
  // Metrics with matching policies still compare.
  assert.equal(
    view.rows.find((entry) => entry.metric === "contribution_per_workflow").relation,
    "same",
  );
});

test("comparison refuses a run that never produced outputs", () => {
  const base = readEconomicsReport(proof());
  const refused = readEconomicsReport(proof({ status: "refused", outputs: [], completeness: "insufficient" }));
  const view = compareEconomicsReports(base, refused);
  assert.equal(view.comparable, false);
  assert.ok(view.blockers.some((blocker) => blocker.field === "Run status"));
});

test("a compatible comparison reports exact direction and flags snapshot drift", () => {
  const left = readEconomicsReport(proof());
  const right = readEconomicsReport(
    proof({
      evidenceSnapshotDigest: "sha256:snapshot-b",
      completeness: "complete_with_assumptions",
      outputs: [
        output("contribution_per_workflow", "4.500", MONEY),
        output("total_cost", "600.00", MONEY),
        output("gross_margin_ratio", "0.40", RATIO),
        output("break_even_volume", "122", COUNT),
        output("payback_seconds", "86400", { kind: "seconds" }),
      ],
    }),
  );
  const view = compareEconomicsReports(left, right);
  assert.equal(view.comparable, true);

  const row = (metric) => view.rows.find((entry) => entry.metric === metric);
  // 4.50 and 4.500 are the same quantity at different scales: exact scaled
  // comparison must not report a change.
  assert.equal(row("contribution_per_workflow").relation, "same");
  assert.equal(row("total_cost").relation, "increased");
  assert.equal(row("gross_margin_ratio").relation, "decreased");
  assert.equal(row("break_even_volume").relation, "same");

  // Differences that do not block comparison still have to be shown.
  assert.deepEqual(view.caveats.map((caveat) => caveat.field).sort(), [
    "Completeness",
    "Evidence snapshot",
  ]);
});

test("a metric missing from one run is indeterminate rather than a delta", () => {
  const left = readEconomicsReport(proof());
  const right = readEconomicsReport(
    proof({ outputs: [output("total_cost", "550.00", MONEY)] }),
  );
  const view = compareEconomicsReports(left, right);
  assert.equal(view.comparable, true);
  const contribution = view.rows.find((row) => row.metric === "contribution_per_workflow");
  assert.equal(contribution.relation, "indeterminate");
  assert.equal(contribution.relationLabel, "Not comparable — a value is unknown");
  assert.equal(contribution.right.kind, "unknown");
});

test("chart bars cannot imply a measured zero for an unknown value", () => {
  const known = { kind: "known", decimal: "50.00" };
  const other = { kind: "known", decimal: "100.00" };
  const unknown = { kind: "unknown", reason: "not_settled", detail: "spend has not settled" };

  assert.equal(barPercent(known, [known, other]), 50);
  assert.equal(barPercent(other, [known, other]), 100);
  // No bar at all, so the chart cannot render unknown as an empty (zero) bar.
  assert.equal(barPercent(unknown, [known, other, unknown]), null);
  // An all-zero row set has no meaningful scale.
  assert.equal(barPercent({ kind: "known", decimal: "0" }, [{ kind: "known", decimal: "0" }]), null);
});

test("a negative value draws no bar and cannot inflate the scale", () => {
  const surplus = { kind: "known", decimal: "-80.00" };
  const cost = { kind: "known", decimal: "100.00" };
  // A negative operating surplus must not render as a healthy 80% bar.
  assert.equal(barPercent(surplus, [surplus, cost]), null);
  // Nor may its magnitude distort the positive rows' scale.
  const small = { kind: "known", decimal: "50.00" };
  const bigNegative = { kind: "known", decimal: "-1000.00" };
  assert.equal(barPercent(small, [small, cost, bigNegative]), 50);
});

test("a known value without a decimal is invalid, never an innocuous blank", () => {
  const report = readEconomicsReport(proof());
  const corrupted = proof();
  corrupted.authoritative_calculation.calculator.outputs = [
    { ...output("total_cost", "1.00", MONEY), value: { state: "known" } },
  ];
  const view = readEconomicsReport(corrupted);
  const row = view.outputs.find((entry) => entry.metric === "total_cost");
  assert.deepEqual(row.value, {
    kind: "unknown",
    reason: "invalid",
    detail: "known value has no decimal",
  });
  assert.equal(valueText(row.value, row.unit), "Unknown (known value has no decimal)");
  assert.ok(report); // untouched fixture still reads
});

test("PascalCase metric names from backend refusal paths still get human labels", () => {
  const report = readEconomicsReport(
    proof({
      status: "needs_input",
      completeness: "insufficient",
      outputs: [],
      refusals: [{ code: "missing_evidence", metrics: ["WorkflowVolume", "LoadedHumanLaborCostPerHour"] }],
    }),
  );
  assert.match(
    report.refusals[0].detail,
    /Missing: Workflow volume, Loaded human labor cost per hour\./,
  );
});

test("a proof naming a different company is refused when a company scope is given", () => {
  const record = proof();
  const scoped = readEconomicsReport(record, {
    companyId: "11111111-1111-4111-8111-111111111111",
  });
  assert.ok(scoped, "the matching company must read");
  const crossTenant = readEconomicsReport(record, {
    companyId: "99999999-9999-4999-8999-999999999999",
  });
  assert.equal(crossTenant, null, "a mismatched company must refuse to read");
});

test("bar scaling uses exact decimals, not floating point", () => {
  const rows = [
    { kind: "known", decimal: "0.1" },
    { kind: "known", decimal: "0.2" },
    { kind: "known", decimal: "0.3" },
  ];
  assert.equal(barPercent(rows[0], rows), 33.3);
  assert.equal(barPercent(rows[1], rows), 66.7);
  assert.equal(barPercent(rows[2], rows), 100);
});

test("malformed decimals are refused instead of coerced", () => {
  const rows = [{ kind: "known", decimal: "1e3" }, { kind: "known", decimal: "5" }];
  assert.equal(barPercent(rows[0], rows), null);
  const left = readEconomicsReport(proof({ outputs: [output("total_cost", "1e3", MONEY)] }));
  const right = readEconomicsReport(proof({ outputs: [output("total_cost", "5", MONEY)] }));
  const view = compareEconomicsReports(left, right);
  assert.equal(view.comparable, true);
  assert.equal(view.rows.find((row) => row.metric === "total_cost").relation, "indeterminate");
});
