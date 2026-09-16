#!/usr/bin/env node

import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const CONFIG_SCHEMA = "hsm.company_os.cost_model_config.v1";
const REPORT_SCHEMA = "hsm.company_os.cost_model_report.v1";

function fail(message) {
  throw new Error(`cost model: ${message}`);
}

function record(value, path) {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail(`${path} must be an object`);
  return value;
}

function text(value, path) {
  if (typeof value !== "string" || !value.trim()) fail(`${path} must be a non-empty string`);
  return value.trim();
}

function number(value, path, { min = 0, max = Number.POSITIVE_INFINITY, integer = false } = {}) {
  if (typeof value !== "number" || !Number.isFinite(value)) fail(`${path} must be a finite number`);
  if (integer && !Number.isInteger(value)) fail(`${path} must be an integer`);
  if (value < min || value > max) fail(`${path} must be between ${min} and ${max}`);
  return value;
}

function exactScales(value) {
  if (!Array.isArray(value) || value.length !== 3 || value[0] !== 1 || value[1] !== 10 || value[2] !== 100) {
    fail("scales must be exactly [1, 10, 100]");
  }
  return value;
}

function fixedCost(value, scale, path) {
  const costs = record(value, path);
  return number(costs[String(scale)], `${path}.${scale}`);
}

function round(value) {
  return Number(value.toFixed(6));
}

function canonicalJson(value) {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${canonicalJson(value[key])}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

function configDigest(config) {
  return `sha256:${createHash("sha256").update(canonicalJson(config)).digest("hex")}`;
}

function validateConfig(config) {
  const root = record(config, "config");
  if (root.schema !== CONFIG_SCHEMA) fail(`schema must be ${CONFIG_SCHEMA}`);
  text(root.model_id, "model_id");
  text(root.as_of, "as_of");
  text(root.currency, "currency");
  const evidence = record(root.evidence, "evidence");
  text(evidence.state, "evidence.state");
  text(evidence.calibration_status, "evidence.calibration_status");
  if (!Array.isArray(evidence.sources) || evidence.sources.length === 0) fail("evidence.sources must be non-empty");
  if (!Array.isArray(evidence.caveats) || evidence.caveats.length === 0) fail("evidence.caveats must be non-empty");
  const infrastructure = record(root.infrastructure_profile ?? {}, "infrastructure_profile");
  for (const key of ["status", "compute", "database", "artifact_storage", "observability", "support"]) {
    text(infrastructure[key], `infrastructure_profile.${key}`);
  }

  const workload = record(root.base_workload, "base_workload");
  number(workload.tenants, "base_workload.tenants", { min: 1, integer: true });
  number(workload.attempted_workflows_per_tenant_month, "base_workload.attempted_workflows_per_tenant_month", { min: 1 });
  for (const key of [
    "input_tokens_per_provider_attempt",
    "output_tokens_per_provider_attempt",
    "artifact_gb_per_attempted_workflow",
    "egress_gb_per_attempted_workflow",
    "observability_gb_per_attempted_workflow",
  ]) number(workload[key], `base_workload.${key}`);

  exactScales(root.scales);
  if (!Array.isArray(root.scenarios) || root.scenarios.length === 0) fail("scenarios must be non-empty");
  const scenarioIds = new Set();
  for (const [index, scenarioValue] of root.scenarios.entries()) {
    const scenario = record(scenarioValue, `scenarios[${index}]`);
    const id = text(scenario.id, `scenarios[${index}].id`);
    if (scenarioIds.has(id)) fail(`scenario id ${id} is duplicated`);
    scenarioIds.add(id);
    number(scenario.workflow_success_rate, "workflow_success_rate", { min: 0, max: 1 });
    number(scenario.provider_attempts_per_attempted_workflow, `scenarios[${index}].provider_attempts_per_attempted_workflow`, { min: 1 });
    number(scenario.human_review_rate, `scenarios[${index}].human_review_rate`, { min: 0, max: 1 });
  }

  const costs = record(root.unit_costs, "unit_costs");
  const provider = record(costs.provider, "unit_costs.provider");
  text(provider.provider, "unit_costs.provider.provider");
  text(provider.model, "unit_costs.provider.model");
  text(provider.price_version, "unit_costs.provider.price_version");
  number(provider.input_usd_per_million_tokens, "unit_costs.provider.input_usd_per_million_tokens");
  number(provider.output_usd_per_million_tokens, "unit_costs.provider.output_usd_per_million_tokens");
  for (const category of ["compute", "database"]) {
    const value = record(costs[category], `unit_costs.${category}`);
    for (const scale of root.scales) fixedCost(value.fixed_usd_per_month_by_scale, scale, `unit_costs.${category}.fixed_usd_per_month_by_scale`);
    number(value.variable_usd_per_attempted_workflow, `unit_costs.${category}.variable_usd_per_attempted_workflow`);
  }
  number(costs.third_party_apis_usd_per_attempted_workflow, "unit_costs.third_party_apis_usd_per_attempted_workflow");
  const storage = record(costs.storage, "unit_costs.storage");
  number(storage.usd_per_gb_month, "unit_costs.storage.usd_per_gb_month");
  number(storage.retention_months, "unit_costs.storage.retention_months", { min: 1 });
  number(costs.egress_usd_per_gb, "unit_costs.egress_usd_per_gb");
  number(costs.observability_usd_per_gb, "unit_costs.observability_usd_per_gb");
  const review = record(costs.human_review, "unit_costs.human_review");
  number(review.active_minutes_per_review, "unit_costs.human_review.active_minutes_per_review");
  number(review.loaded_labor_usd_per_hour, "unit_costs.human_review.loaded_labor_usd_per_hour");
  const support = record(costs.support, "unit_costs.support");
  number(support.hours_per_1000_successful_workflows, "unit_costs.support.hours_per_1000_successful_workflows");
  number(support.loaded_labor_usd_per_hour, "unit_costs.support.loaded_labor_usd_per_hour");
  return root;
}

function calculateScenario(config, scale, scenario) {
  const workload = config.base_workload;
  const costs = config.unit_costs;
  const attempted = workload.tenants * scale * workload.attempted_workflows_per_tenant_month;
  const successful = attempted * scenario.workflow_success_rate;
  const providerAttempts = attempted * scenario.provider_attempts_per_attempted_workflow;
  const provider = providerAttempts * (
    workload.input_tokens_per_provider_attempt * costs.provider.input_usd_per_million_tokens
    + workload.output_tokens_per_provider_attempt * costs.provider.output_usd_per_million_tokens
  ) / 1_000_000;
  const compute = fixedCost(costs.compute.fixed_usd_per_month_by_scale, scale, "unit_costs.compute.fixed_usd_per_month_by_scale")
    + attempted * costs.compute.variable_usd_per_attempted_workflow;
  const database = fixedCost(costs.database.fixed_usd_per_month_by_scale, scale, "unit_costs.database.fixed_usd_per_month_by_scale")
    + attempted * costs.database.variable_usd_per_attempted_workflow;
  const thirdPartyApis = attempted * costs.third_party_apis_usd_per_attempted_workflow;
  const storage = attempted * workload.artifact_gb_per_attempted_workflow
    * costs.storage.retention_months * costs.storage.usd_per_gb_month;
  const egress = attempted * workload.egress_gb_per_attempted_workflow * costs.egress_usd_per_gb;
  const observability = attempted * workload.observability_gb_per_attempted_workflow * costs.observability_usd_per_gb;
  const humanReview = attempted * scenario.human_review_rate
    * costs.human_review.active_minutes_per_review / 60
    * costs.human_review.loaded_labor_usd_per_hour;
  const support = successful / 1000 * costs.support.hours_per_1000_successful_workflows
    * costs.support.loaded_labor_usd_per_hour;
  const monthlyCost = {
    provider: round(provider),
    compute: round(compute),
    database: round(database),
    third_party_apis: round(thirdPartyApis),
    storage: round(storage),
    egress: round(egress),
    observability: round(observability),
    human_review: round(humanReview),
    support: round(support),
  };
  monthlyCost.total = round(Object.values(monthlyCost).reduce((sum, value) => sum + value, 0));
  return {
    id: scenario.id,
    workload: {
      tenants: workload.tenants * scale,
      attempted_workflows: round(attempted),
      successful_workflows: round(successful),
      unsuccessful_workflows: round(attempted - successful),
      provider_attempts: round(providerAttempts),
      retry_amplification: scenario.provider_attempts_per_attempted_workflow,
    },
    monthly_cost_usd: monthlyCost,
    cost_per_attempted_workflow_usd: round(monthlyCost.total / attempted),
    cost_per_successful_workflow_usd: successful > 0 ? round(monthlyCost.total / successful) : null,
  };
}

function buildCalibration(config, configSha256, scales, actuals) {
  if (actuals == null) {
    return {
      status: "pending_actuals",
      message: "No later observed cost window was supplied; this model is deterministic planning evidence, not a calibrated forecast.",
    };
  }
  const evidence = record(actuals, "actuals");
  if (evidence.schema !== "hsm.company_os.cost_model_actuals.v1") {
    fail("actuals schema must be hsm.company_os.cost_model_actuals.v1");
  }
  if (evidence.model_id !== config.model_id) fail("actuals model_id must match config model_id");
  if (evidence.config_sha256 !== configSha256) fail("actuals config_sha256 must match the exact config digest");
  const observedAsOf = text(evidence.observed_as_of, "actuals.observed_as_of");
  if (!Array.isArray(evidence.observations) || evidence.observations.length === 0) {
    fail("actuals.observations must be non-empty");
  }
  const seen = new Set();
  const comparisons = evidence.observations.map((value, index) => {
    const observation = record(value, `actuals.observations[${index}]`);
    const scale = number(observation.scale, `actuals.observations[${index}].scale`, { min: 1, integer: true });
    const scenarioId = text(observation.scenario_id, `actuals.observations[${index}].scenario_id`);
    const key = `${scale}:${scenarioId}`;
    if (seen.has(key)) fail(`actuals observation ${key} is duplicated`);
    seen.add(key);
    const predicted = scales
      .find((entry) => entry.scale === scale)
      ?.scenarios.find((scenario) => scenario.id === scenarioId);
    if (!predicted) fail(`actuals observation ${key} does not match a modeled scale and scenario`);
    const attempted = number(observation.attempted_workflows, `actuals.observations[${index}].attempted_workflows`, { min: 1 });
    const successful = number(observation.successful_workflows, `actuals.observations[${index}].successful_workflows`, { min: 0, max: attempted });
    if (attempted !== predicted.workload.attempted_workflows || successful !== predicted.workload.successful_workflows) {
      fail(`actuals observation ${key} workload must match the modeled attempted and successful workflow counts`);
    }
    const observedTotal = number(observation.monthly_total_cost_usd, `actuals.observations[${index}].monthly_total_cost_usd`);
    const predictionError = predicted.monthly_cost_usd.total - observedTotal;
    return {
      scale,
      scenario_id: scenarioId,
      predicted_monthly_total_cost_usd: predicted.monthly_cost_usd.total,
      observed_monthly_total_cost_usd: round(observedTotal),
      prediction_error_usd: round(predictionError),
      absolute_percentage_error: observedTotal > 0 ? round(Math.abs(predictionError) / observedTotal) : null,
      predicted_cost_per_successful_workflow_usd: predicted.cost_per_successful_workflow_usd,
      observed_cost_per_successful_workflow_usd: successful > 0 ? round(observedTotal / successful) : null,
    };
  });
  return {
    status: "observed_comparison",
    observed_as_of: observedAsOf,
    comparisons,
    message: "Prediction error is descriptive calibration evidence; it does not by itself approve a release or future forecast.",
  };
}

export function calculateCostModel(input, actuals = null) {
  const config = validateConfig(input);
  const configSha256 = configDigest(config);
  const scales = config.scales.map((scale) => ({
    scale,
    scenarios: config.scenarios.map((scenario) => calculateScenario(config, scale, scenario)),
  }));
  return {
    schema: REPORT_SCHEMA,
    model_id: config.model_id,
    config_sha256: configSha256,
    as_of: config.as_of,
    currency: config.currency,
    evidence: config.evidence,
    infrastructure_profile: config.infrastructure_profile,
    provider_price: config.unit_costs.provider,
    formulas: {
      attempted_workflows: "base_tenants * scale * attempted_workflows_per_tenant_month",
      provider_cost: "provider_attempts * (input_tokens * input_rate + output_tokens * output_rate) / 1_000_000",
      cost_per_attempted_workflow: "monthly_total_cost / attempted_workflows",
      cost_per_successful_workflow: "monthly_total_cost / successful_workflows",
    },
    scales,
    calibration: buildCalibration(config, configSha256, scales, actuals),
  };
}

function parseArgs(argv) {
  const options = { config: "config/company-os-cost-model.v1.json", actuals: null, write: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--config") options.config = argv[++index] ?? fail("--config requires a path");
    else if (arg === "--actuals") options.actuals = argv[++index] ?? fail("--actuals requires a path");
    else if (arg === "--write") options.write = argv[++index] ?? fail("--write requires a path");
    else if (arg === "--help") {
      process.stdout.write("Usage: node scripts/company-os-cost-model.mjs [--config FILE] [--actuals FILE] [--write FILE]\n");
      process.exit(0);
    } else fail(`unknown argument: ${arg}`);
  }
  return options;
}

function runCli(argv) {
  const options = parseArgs(argv);
  const configPath = resolve(options.config);
  let config;
  try {
    config = JSON.parse(readFileSync(configPath, "utf8"));
  } catch (error) {
    fail(`cannot read config ${configPath}: ${error.message}`);
  }
  let actuals = null;
  if (options.actuals) {
    const actualsPath = resolve(options.actuals);
    try {
      actuals = JSON.parse(readFileSync(actualsPath, "utf8"));
    } catch (error) {
      fail(`cannot read actuals ${actualsPath}: ${error.message}`);
    }
  }
  const report = calculateCostModel(config, actuals);
  const output = `${JSON.stringify(report, null, 2)}\n`;
  if (options.write) {
    const outputPath = resolve(options.write);
    mkdirSync(dirname(outputPath), { recursive: true });
    writeFileSync(outputPath, output);
  }
  process.stdout.write(output);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  try {
    runCli(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  }
}
