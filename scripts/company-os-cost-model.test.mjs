import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { calculateCostModel } from "./company-os-cost-model.mjs";

const workedExample = {
  schema: "hsm.company_os.cost_model_config.v1",
  model_id: "worked-example",
  as_of: "2026-09-15",
  currency: "USD",
  evidence: {
    state: "estimated",
    calibration_status: "uncalibrated",
    sources: ["worked-example"],
    caveats: ["test fixture"],
  },
  infrastructure_profile: {
    status: "fixture",
    compute: "fixture compute",
    database: "fixture database",
    artifact_storage: "fixture storage",
    observability: "fixture observability",
    support: "fixture support",
  },
  base_workload: {
    tenants: 2,
    attempted_workflows_per_tenant_month: 100,
    input_tokens_per_provider_attempt: 1000,
    output_tokens_per_provider_attempt: 500,
    artifact_gb_per_attempted_workflow: 0.001,
    egress_gb_per_attempted_workflow: 0.0005,
    observability_gb_per_attempted_workflow: 0.0002,
  },
  scales: [1, 10, 100],
  scenarios: [
    {
      id: "baseline",
      workflow_success_rate: 0.8,
      provider_attempts_per_attempted_workflow: 1.5,
      human_review_rate: 0.25,
    },
  ],
  unit_costs: {
    provider: {
      provider: "fixture-provider",
      model: "fixture-model",
      price_version: "fixture-v1",
      input_usd_per_million_tokens: 2,
      output_usd_per_million_tokens: 4,
    },
    compute: {
      fixed_usd_per_month_by_scale: { "1": 10, "10": 20, "100": 30 },
      variable_usd_per_attempted_workflow: 0.1,
    },
    database: {
      fixed_usd_per_month_by_scale: { "1": 5, "10": 10, "100": 20 },
      variable_usd_per_attempted_workflow: 0.05,
    },
    third_party_apis_usd_per_attempted_workflow: 0.02,
    storage: { usd_per_gb_month: 0.02, retention_months: 3 },
    egress_usd_per_gb: 0.1,
    observability_usd_per_gb: 0.5,
    human_review: { active_minutes_per_review: 2, loaded_labor_usd_per_hour: 60 },
    support: { hours_per_1000_successful_workflows: 10, loaded_labor_usd_per_hour: 50 },
  },
};

test("models the complete monthly cost stack and retry/loss economics at 1x, 10x, and 100x", () => {
  const report = calculateCostModel(workedExample);

  assert.equal(report.schema, "hsm.company_os.cost_model_report.v1");
  assert.deepEqual(report.scales.map((entry) => entry.scale), [1, 10, 100]);
  const oneX = report.scales[0].scenarios[0];
  assert.deepEqual(oneX.workload, {
    tenants: 2,
    attempted_workflows: 200,
    successful_workflows: 160,
    unsuccessful_workflows: 40,
    provider_attempts: 300,
    retry_amplification: 1.5,
  });
  assert.deepEqual(oneX.monthly_cost_usd, {
    provider: 1.2,
    compute: 30,
    database: 15,
    third_party_apis: 4,
    storage: 0.012,
    egress: 0.01,
    observability: 0.02,
    human_review: 100,
    support: 80,
    total: 230.242,
  });
  assert.equal(oneX.cost_per_attempted_workflow_usd, 1.15121);
  assert.equal(oneX.cost_per_successful_workflow_usd, 1.439013);
  assert.equal(report.calibration.status, "pending_actuals");
});

test("refuses invalid success rates instead of turning unknown economics into zero", () => {
  const invalid = structuredClone(workedExample);
  invalid.scenarios[0].workflow_success_rate = 1.1;

  assert.throws(
    () => calculateCostModel(invalid),
    /workflow_success_rate must be between 0 and 1/,
  );
});

test("CLI emits the deterministic report from an explicit versioned config", () => {
  const directory = mkdtempSync(join(tmpdir(), "company-os-cost-model-"));
  const configPath = join(directory, "config.json");
  writeFileSync(configPath, `${JSON.stringify(workedExample)}\n`);

  const stdout = execFileSync(
    process.execPath,
    [new URL("./company-os-cost-model.mjs", import.meta.url).pathname, "--config", configPath],
    { encoding: "utf8" },
  );
  const report = JSON.parse(stdout);

  assert.equal(report.model_id, "worked-example");
  assert.match(report.config_sha256, /^sha256:[0-9a-f]{64}$/);
  assert.equal(report.scales[2].scale, 100);
});

test("checked-in planning baseline exposes retry degradation without claiming calibration", () => {
  const scriptPath = new URL("./company-os-cost-model.mjs", import.meta.url).pathname;
  const root = new URL("../", import.meta.url).pathname;
  const report = JSON.parse(execFileSync(process.execPath, [scriptPath], { cwd: root, encoding: "utf8" }));

  assert.equal(report.evidence.state, "estimated");
  assert.equal(report.calibration.status, "pending_actuals");
  assert.deepEqual(
    report.scales[0].scenarios.map((scenario) => scenario.id),
    ["planning_baseline", "provider_degraded"],
  );
  assert.ok(
    report.scales[0].scenarios[1].cost_per_successful_workflow_usd
      > report.scales[0].scenarios[0].cost_per_successful_workflow_usd,
  );
});

test("backtest binds later actuals to the model and reports prediction error", () => {
  const baseline = calculateCostModel(workedExample);
  const report = calculateCostModel(workedExample, {
    schema: "hsm.company_os.cost_model_actuals.v1",
    model_id: "worked-example",
    config_sha256: baseline.config_sha256,
    observed_as_of: "2026-10-15",
    observations: [{
      scale: 1,
      scenario_id: "baseline",
      attempted_workflows: 200,
      successful_workflows: 160,
      monthly_total_cost_usd: 240,
    }],
  });

  assert.equal(report.calibration.status, "observed_comparison");
  assert.equal(report.calibration.observed_as_of, "2026-10-15");
  assert.deepEqual(report.calibration.comparisons[0], {
    scale: 1,
    scenario_id: "baseline",
    predicted_monthly_total_cost_usd: 230.242,
    observed_monthly_total_cost_usd: 240,
    prediction_error_usd: -9.758,
    absolute_percentage_error: 0.040658,
    predicted_cost_per_successful_workflow_usd: 1.439013,
    observed_cost_per_successful_workflow_usd: 1.5,
  });

  assert.throws(
    () => calculateCostModel(workedExample, {
      schema: "hsm.company_os.cost_model_actuals.v1",
      model_id: "another-model",
      config_sha256: baseline.config_sha256,
      observed_as_of: "2026-10-15",
      observations: [],
    }),
    /actuals model_id must match config model_id/,
  );
});
