#!/usr/bin/env node

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { spawnSync } from "node:child_process";

const root = process.cwd();
const inventoryPath = "docs/company-os/RUNTIME_INVENTORY.json";
const catalogPath = "docs/company-os/BINARY_CONSOLIDATION_CATALOG.json";
const inventory = JSON.parse(readFileSync(inventoryPath, "utf8"));
const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
const failures = [];

const allowedDecisions = new Set([
  "canonical",
  "adapter",
  "migration-only",
  "research",
  "retire",
]);

// ── Retirement deadlines ────────────────────────────────────────────────────
//
// WHY THIS EXISTS. `owner` + `decision` already say who retires a duplicate and
// what the outcome is. Neither says *when*. A duplicate path with no date is a
// duplicate forever: no gate fails, so nothing has to move, and the inventory
// degrades into a description of the status quo rather than a plan against it.
// Every row whose decision carries a retirement obligation must therefore name
// a date and the gate that owns the removal, and this contract fails once that
// date passes.
//
// SLIPPAGE IS LEGAL, NEVER SILENT. Real schedules move. A date can only move by
// appending an attributed `extensions` entry — who granted it, why, and from
// what to what. Each hop is capped, and the running total is printed in the
// report, so a path that has slipped four times looks nothing like one that has
// slipped once. That asymmetry is the ratchet: keeping a duplicate alive stays
// possible but gets progressively more expensive to justify.
//
// TIME IS AN INPUT, NOT AN AMBIENT FACT. `HSM_RUNTIME_INVENTORY_TODAY` overrides
// "now" so the contract's own tests can pin a date instead of drifting into
// failure the day a fixture deadline passes.
const {
  RETIREMENT_OBLIGED,
  checkRetirementClock,
  resolveToday,
} = await import("./lib/retirement-clock.mjs");
const { binaryCatalogKey, stripRustLineComments } = await import("./lib/runtime-source-matching.mjs");
const warnings = [];
const { today, raw: todayRaw } = resolveToday();
if (!today) {
  failures.push(`HSM_RUNTIME_INVENTORY_TODAY is not an ISO yyyy-mm-dd date: ${todayRaw}`);
}

/** Fold one row's clock result into the script-level failure/warning lists. */
function applyRetirementClock(key, row, obliged) {
  const result = checkRetirementClock(key, row, obliged, today);
  failures.push(...result.failures);
  warnings.push(...result.warnings);
  return result.slipped;
}

const retirementSlippage = {};

if (inventory.schema !== "hsm.runtime_inventory.v1") {
  failures.push(`unexpected inventory schema: ${inventory.schema}`);
}

const seenIds = new Set();
let inventoryRows = 0;
for (const [category, rows] of Object.entries(inventory.inventories ?? {})) {
  if (!Array.isArray(rows) || rows.length === 0) {
    failures.push(`${category} has no inventory rows`);
    continue;
  }
  for (const row of rows) {
    inventoryRows += 1;
    const key = `${category}:${row.id}`;
    if (seenIds.has(key)) failures.push(`duplicate inventory id: ${key}`);
    seenIds.add(key);
    if (!allowedDecisions.has(row.decision)) {
      failures.push(`${key} has invalid decision ${row.decision}`);
    }
    if (!row.owner?.trim()) failures.push(`${key} has no owner`);
    if (!row.migration?.trim()) failures.push(`${key} has no migration decision`);
    const slipped = applyRetirementClock(key, row, RETIREMENT_OBLIGED.has(row.decision));
    if (slipped > 0) retirementSlippage[key] = slipped;
    if (row.status === "removed") {
      // A removed row keeps its history but its path must stay deleted so a
      // retired runtime cannot silently reappear.
      if (row.decision !== "retire") {
        failures.push(`${key} is removed but its decision is not retire`);
      }
      if (row.path && existsSync(join(root, row.path))) {
        failures.push(`${key} is recorded removed but its path still exists: ${row.path}`);
      }
    } else if (!row.path || !existsSync(join(root, row.path))) {
      failures.push(`${key} path does not exist: ${row.path}`);
    }
  }
}

const metadataResult = spawnSync(
  "cargo",
  ["metadata", "--no-deps", "--format-version", "1"],
  { cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
);
if (metadataResult.status !== 0) {
  failures.push(`cargo metadata failed: ${metadataResult.stderr.trim()}`);
}

// Gate 6/7 canonical dependency lane: concrete edge adapters must stay absent
// from the default Company OS/root build. Cargo metadata alone only proves a
// declaration is optional; the resolved tree proves feature unification did
// not pull it back in transitively.
const defaultTreeResult = spawnSync(
  "cargo",
  [
    "tree",
    "-p",
    "hyper-stigmergy",
    "--no-default-features",
    "--edges",
    "normal",
    "--prefix",
    "none",
    "--format",
    "{p}",
  ],
  { cwd: root, encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
);
const forbiddenDefaultAdapterPackages = [
  "crossterm",
  "imap",
  "mailparse",
  "ollama-rs",
  "opentelemetry",
  "opentelemetry-otlp",
  "opentelemetry_sdk",
  "ratatui",
  "reedline",
  "rust-s3",
  "serenity",
  "teloxide",
  "tracing-opentelemetry",
  "wasmtime",
];
let resolvedForbiddenDefaultAdapters = [];
if (defaultTreeResult.status !== 0) {
  failures.push(`default cargo tree failed: ${defaultTreeResult.stderr.trim()}`);
} else {
  const resolved = new Set(
    defaultTreeResult.stdout
      .split("\n")
      .map((line) => line.trim().split(/\s+/)[0])
      .filter(Boolean),
  );
  resolvedForbiddenDefaultAdapters = forbiddenDefaultAdapterPackages.filter((name) =>
    resolved.has(name),
  );
  if (resolvedForbiddenDefaultAdapters.length) {
    failures.push(
      `canonical default dependency lane includes concrete adapters: ${resolvedForbiddenDefaultAdapters.join(", ")}`,
    );
  }
}

let rustBins = [];
let corePackage = null;
let adaptersPackage = null;
let cliPackage = null;
let runtimePackage = null;
let companyCorePackage = null;
let companyApiPackage = null;
let apiContractPackage = null;
let metadataPackages = [];
if (metadataResult.status === 0) {
  const metadata = JSON.parse(metadataResult.stdout);
  metadataPackages = metadata.packages;
  const rootPackage = metadata.packages.find((entry) => entry.name === "hyper-stigmergy");
  corePackage = metadata.packages.find((entry) => entry.name === "hsm-agent-core");
  adaptersPackage = metadata.packages.find((entry) => entry.name === "hsm-agent-adapters");
  cliPackage = metadata.packages.find((entry) => entry.name === "hsm-agent-cli");
  runtimePackage = metadata.packages.find((entry) => entry.name === "hsm-agent-runtime");
  companyCorePackage = metadata.packages.find((entry) => entry.name === "company-os-core");
  companyApiPackage = metadata.packages.find((entry) => entry.name === "company-os-api");
  apiContractPackage = metadata.packages.find((entry) => entry.name === "hsm-api-contract");
  rustBins = metadata.packages
    .flatMap((entry) => entry.targets)
    .filter((target) => target.kind.includes("bin"))
    .map((target) => binaryCatalogKey(target.src_path, metadata.workspace_root))
    .sort();
}

const duplicateRustBins = rustBins.filter((file, index) => rustBins[index - 1] === file);
if (duplicateRustBins.length) {
  failures.push(`Cargo binary catalog keys collide: ${duplicateRustBins.join(", ")}`);
}

if (!adaptersPackage) {
  failures.push("hsm-agent-adapters package is missing from Cargo metadata");
}
if (!cliPackage) {
  failures.push("hsm-agent-cli package is missing from Cargo metadata");
}
if (!runtimePackage) {
  failures.push("hsm-agent-runtime package is missing from Cargo metadata");
}
if (!companyCorePackage) {
  failures.push("company-os-core package is missing from Cargo metadata");
}
if (!companyApiPackage) {
  failures.push("company-os-api package is missing from Cargo metadata");
}
if (!apiContractPackage) {
  failures.push("hsm-api-contract package is missing from Cargo metadata");
}

const catalogBins = (catalog.binaries ?? []).map((entry) => entry.file).sort();
const duplicateCatalogBins = catalogBins.filter((file, index) => catalogBins[index - 1] === file);
if (duplicateCatalogBins.length) {
  failures.push(`duplicate binary catalog rows: ${duplicateCatalogBins.join(", ")}`);
}
if (catalog.binary_count !== catalogBins.length) {
  failures.push(`binary_count=${catalog.binary_count}, catalog rows=${catalogBins.length}`);
}
const missingBins = rustBins.filter((file) => !catalogBins.includes(file));
const staleBins = catalogBins.filter((file) => !rustBins.includes(file));
if (missingBins.length) failures.push(`Cargo binaries missing from catalog: ${missingBins.join(", ")}`);
if (staleBins.length) failures.push(`catalog binaries absent from Cargo metadata: ${staleBins.join(", ")}`);
for (const row of catalog.binaries ?? []) {
  if (!catalog.targets?.includes(row.target)) {
    failures.push(`${row.file} has unknown consolidation target ${row.target}`);
  }
  const decision = catalog.decision_map?.[row.target];
  if (!allowedDecisions.has(decision)) {
    failures.push(`${row.file} target ${row.target} has no valid runtime decision mapping`);
  }
  if (!row.notes?.trim()) failures.push(`${row.file} has no migration/isolation note`);
  // A binary inherits its obligation from the target it is consolidating into,
  // so the clock is keyed off decision_map rather than a field on the row.
  const binarySlipped = applyRetirementClock(
    `binary:${row.file}`,
    row,
    RETIREMENT_OBLIGED.has(decision),
  );
  if (binarySlipped > 0) retirementSlippage[`binary:${row.file}`] = binarySlipped;
}

const allowedCoreDependencies = new Set([
  "event-listener",
  "futures-channel",
  "futures-util",
  "serde",
  "serde_json",
  "thiserror",
]);
const coreDependencies = (corePackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null)
  .map((dependency) => dependency.name)
  .sort();
const forbiddenCoreDependencies = coreDependencies.filter(
  (dependency) => !allowedCoreDependencies.has(dependency),
);
if (forbiddenCoreDependencies.length) {
  failures.push(`hsm-agent-core has forbidden direct dependencies: ${forbiddenCoreDependencies.join(", ")}`);
}

function rustFiles(directory) {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.isFile() && entry.name.endsWith(".rs") ? [path] : [];
  });
}

function sourceFiles(directory, extensions) {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return sourceFiles(path, extensions);
    return entry.isFile() && extensions.some((extension) => entry.name.endsWith(extension)) ? [path] : [];
  });
}

const forbiddenCoreSource = [
  /\bsqlx::/,
  /\breqwest::/,
  /\baxum::/,
  /\bcrate::company_os\b/,
  /\bhyper_stigmergy::/,
  /\bToolRegistry\b/,
  /\b(?:Ollama|OpenRouter|Anthropic|Bedrock)(?:Client|Config|Provider|Transport)\b/,
];
const coreSourceFiles = rustFiles(join(root, "crates/hsm-agent-core/src"));
for (const file of coreSourceFiles) {
  const source = readFileSync(file, "utf8");
  const match = forbiddenCoreSource.find((pattern) => pattern.test(source));
  if (match) {
    failures.push(`hsm-agent-core source coupling ${match} in ${relative(root, file)}`);
  }
}

const allowedCorePublicTypes = [
  "Agent",
  "AgentBuilder",
  "AgentError",
  "AgentRuntime",
  "AgentEvent",
  "AgentEventKind",
  "AgentEvents",
  "EventError",
  "EventSink",
  "Prompt",
  "Turn",
  "TurnCancellation",
  "TurnExecutor",
  "TurnResult",
].sort();
const corePublicTypes = coreSourceFiles
  .flatMap((file) => {
    const source = readFileSync(file, "utf8");
    return [...source.matchAll(/\bpub\s+(?:struct|enum|trait)\s+([A-Za-z0-9_]+)/g)].map(
      (match) => match[1],
    );
  })
  .sort();
if (JSON.stringify(corePublicTypes) !== JSON.stringify(allowedCorePublicTypes)) {
  failures.push(
    `hsm-agent-core public types changed: expected ${allowedCorePublicTypes.join(", ")}; got ${corePublicTypes.join(", ")}`,
  );
}
if (!existsSync(join(root, "crates/hsm-agent-core/README.md"))) {
  failures.push("hsm-agent-core README is missing");
}

const expectedAdapterCrates = [
  "hsm-agent-context",
  "hsm-agent-core",
  "hsm-agent-tools",
  "hsm-agent-transport",
];
const allowedAdapterDependencies = [
  "async-trait",
  ...expectedAdapterCrates,
  "serde",
  "serde_json",
  "sha2",
  "thiserror",
].sort();
const adapterDependencies = (adaptersPackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null)
  .map((dependency) => dependency.name)
  .sort();
if (JSON.stringify(adapterDependencies) !== JSON.stringify(allowedAdapterDependencies)) {
  failures.push(
    `hsm-agent-adapters direct dependencies changed: expected ${allowedAdapterDependencies.join(", ")}; got ${adapterDependencies.join(", ")}`,
  );
}
const adapterCrateDependencies = (adaptersPackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null && dependency.path)
  .map((dependency) => dependency.name)
  .sort();
if (JSON.stringify(adapterCrateDependencies) !== JSON.stringify(expectedAdapterCrates)) {
  failures.push(
    `hsm-agent-adapters internal dependencies changed: expected ${expectedAdapterCrates.join(", ")}; got ${adapterCrateDependencies.join(", ")}`,
  );
}

const forbiddenAdapterSource = [
  /\bsqlx::/,
  /\breqwest::/,
  /\baxum::/,
  /\bcrate::company_os\b/,
  /\bhyper_stigmergy::/,
  /\bToolRegistry\b/,
  /\b(?:Ollama|OpenRouter|Anthropic|Bedrock)(?:Client|Config|Provider|Transport)\b/,
  /\b(?:Postgres|PgPool|CredentialStore|CompanyId)\b/,
];
const adapterSourceRoot = join(root, "crates/hsm-agent-adapters/src");
const adapterSourceFiles = existsSync(adapterSourceRoot) ? rustFiles(adapterSourceRoot) : [];
for (const file of adapterSourceFiles) {
  const source = readFileSync(file, "utf8");
  const match = forbiddenAdapterSource.find((pattern) => pattern.test(source));
  if (match) {
    failures.push(`hsm-agent-adapters source coupling ${match} in ${relative(root, file)}`);
  }
}
const requiredAdapterTraits = [
  "ExecutionAdapter",
  "GovernanceAdapter",
  "MemoryAdapter",
  "PersistenceAdapter",
];
const adapterPublicTraits = adapterSourceFiles
  .flatMap((file) => {
    const source = readFileSync(file, "utf8");
    return [...source.matchAll(/\bpub\s+trait\s+([A-Za-z0-9_]+)/g)].map((match) => match[1]);
  })
  .sort();
if (JSON.stringify(adapterPublicTraits) !== JSON.stringify(requiredAdapterTraits)) {
  failures.push(
    `hsm-agent-adapters public traits changed: expected ${requiredAdapterTraits.join(", ")}; got ${adapterPublicTraits.join(", ")}`,
  );
}
if (!existsSync(join(root, "crates/hsm-agent-adapters/README.md"))) {
  failures.push("hsm-agent-adapters README is missing");
}

const expectedRuntimeWorkspaceDependencies = ["hsm-agent-core"];
const runtimeWorkspaceDependencies = (runtimePackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null && dependency.path)
  .map((dependency) => dependency.name)
  .sort();
if (JSON.stringify(runtimeWorkspaceDependencies) !== JSON.stringify(expectedRuntimeWorkspaceDependencies)) {
  failures.push(
    `hsm-agent-runtime workspace dependencies changed: expected ${expectedRuntimeWorkspaceDependencies.join(", ")}; got ${runtimeWorkspaceDependencies.join(", ")}`,
  );
}
const forbiddenRuntimeSource = [
  /\bsqlx::/,
  /\breqwest::/,
  /\baxum::/,
  /\bcrate::company_os\b/,
  /\bhyper_stigmergy::/,
  /\bToolRegistry\b/,
  /\b(?:Postgres|PgPool|CredentialStore|CompanyId)\b/,
];
const runtimeSourceRoot = join(root, "crates/hsm-agent-runtime/src");
const runtimeSourceFiles = existsSync(runtimeSourceRoot) ? rustFiles(runtimeSourceRoot) : [];
for (const file of runtimeSourceFiles) {
  const source = stripRustLineComments(readFileSync(file, "utf8"));
  const match = forbiddenRuntimeSource.find((pattern) => pattern.test(source));
  if (match) {
    failures.push(`hsm-agent-runtime source coupling ${match} in ${relative(root, file)}`);
  }
}

const expectedCliWorkspaceDependencies = [
  "hsm-agent-core",
  "hsm-agent-provider-http",
  "hsm-agent-runtime",
  // The headless adapter owns the typed tool ABI and its explicitly enabled
  // lazy MCP bridge. This is a downward dependency, not a Company OS edge.
  "hsm-agent-tools",
  "hsm-agent-transport",
];
const cliWorkspaceDependencies = (cliPackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null && dependency.path)
  .map((dependency) => dependency.name)
  .sort();
if (JSON.stringify(cliWorkspaceDependencies) !== JSON.stringify(expectedCliWorkspaceDependencies)) {
  failures.push(
    `hsm-agent-cli workspace dependencies changed: expected ${expectedCliWorkspaceDependencies.join(", ")}; got ${cliWorkspaceDependencies.join(", ")}`,
  );
}
const forbiddenCliSource = [
  /\bsqlx::/,
  /\bcrate::company_os\b/,
  /\bhyper_stigmergy::/,
  /\bToolRegistry\b/,
  /\b(?:Postgres|PgPool|CredentialStore|CompanyId)\b/,
];
const cliSourceRoot = join(root, "crates/hsm-agent-cli/src");
const cliSourceFiles = existsSync(cliSourceRoot) ? rustFiles(cliSourceRoot) : [];
for (const file of cliSourceFiles) {
  const source = readFileSync(file, "utf8");
  const match = forbiddenCliSource.find((pattern) => pattern.test(source));
  if (match) {
    failures.push(`hsm-agent-cli source coupling ${match} in ${relative(root, file)}`);
  }
}

// Gate 5: Company OS product state and orchestration must remain above the
// reusable kernel, with an enforced one-way core -> API -> composition shape.
const companyCoreDependencies = (companyCorePackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null)
  .map((dependency) => dependency.name)
  .sort();
// serde/serde_json joined when company-os-core took over the embeddable agent
// handle surface (Agent/AgentBuilder/Turn/EventSink — bead
// hsm-hsm-agent-core-crate-qej): event payloads serialize in the kernel itself.
// hsm-api-contract (40093a38d, portable packs) supplies the shared pack and
// company-op envelopes; company-os-decision-engine (03a059cdd) is the pure
// engine behind inventory_pilot_episode (docs/company-os/decision-engine.md).
// Both are leaf crates with no Company OS or I/O dependencies of their own.
const expectedCompanyCoreDependencies = [
  "anyhow",
  "chrono",
  "company-os-decision-engine",
  "hsm-api-contract",
  "serde",
  "serde_json",
  "sha2",
  "sqlx",
  "uuid",
];
if (JSON.stringify(companyCoreDependencies) !== JSON.stringify(expectedCompanyCoreDependencies)) {
  failures.push(
    `company-os-core direct dependencies changed: expected ${expectedCompanyCoreDependencies.join(", ")}; got ${companyCoreDependencies.join(", ")}`,
  );
}

const companyApiDependencies = (companyApiPackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null)
  .map((dependency) => dependency.name)
  .sort();
// chrono and uuid (df1fb9aa8) type the timestamp and id fields of the decision
// and improvement episode contracts; both are already company-os-core deps.
const expectedCompanyApiDependencies = [
  "chrono",
  "company-os-core",
  "hsm-api-contract",
  "serde",
  "serde_json",
  "uuid",
];
if (JSON.stringify(companyApiDependencies) !== JSON.stringify(expectedCompanyApiDependencies)) {
  failures.push(
    `company-os-api direct dependencies changed: expected ${expectedCompanyApiDependencies.join(", ")}; got ${companyApiDependencies.join(", ")}`,
  );
}

const apiContractDependencies = (apiContractPackage?.dependencies ?? [])
  .filter((dependency) => dependency.kind === null)
  .map((dependency) => dependency.name)
  .sort();
// Shared extension envelopes compute their own canonical content digests so
// every caller signs identical bytes without depending on a product layer.
const expectedApiContractDependencies = [
  "chrono",
  "hsm-core",
  "serde",
  "serde_json",
  "sha2",
  "uuid",
];
if (JSON.stringify(apiContractDependencies) !== JSON.stringify(expectedApiContractDependencies)) {
  failures.push(
    `hsm-api-contract direct dependencies changed: expected ${expectedApiContractDependencies.join(", ")}; got ${apiContractDependencies.join(", ")}`,
  );
}

const apiContractSourceRoot = join(root, "crates/hsm-api-contract/src");
const apiContractSourceFiles = existsSync(apiContractSourceRoot) ? rustFiles(apiContractSourceRoot) : [];
const forbiddenApiContractSource = [
  /\bsqlx::/,
  /\baxum::/,
  /\bcompany_os_(?:api|core)::/,
  /\bhyper_stigmergy::/,
  /\b(?:Ollama|OpenRouter|Anthropic|Bedrock)(?:Client|Config|Provider|Transport)\b/,
];
for (const file of apiContractSourceFiles) {
  const source = readFileSync(file, "utf8");
  const match = forbiddenApiContractSource.find((pattern) => pattern.test(source));
  if (match) failures.push(`hsm-api-contract source coupling ${match} in ${relative(root, file)}`);
}

const companyCoreSourceRoot = join(root, "crates/company-os-core/src");
const companyCoreSourceFiles = existsSync(companyCoreSourceRoot) ? rustFiles(companyCoreSourceRoot) : [];
const forbiddenCompanyCoreSource = [
  /\baxum::/,
  /\bcompany_os_api::/,
  /\bhyper_stigmergy::/,
  /\bConsoleState\b/,
  /\bEnhancedPersonalAgent\b/,
  /\bcrate::(?:personal|tools)\b/,
];
for (const file of companyCoreSourceFiles) {
  const source = readFileSync(file, "utf8");
  const match = forbiddenCompanyCoreSource.find((pattern) => pattern.test(source));
  if (match) failures.push(`company-os-core source coupling ${match} in ${relative(root, file)}`);
}

const companyApiSourceRoot = join(root, "crates/company-os-api/src");
const companyApiSourceFiles = existsSync(companyApiSourceRoot) ? rustFiles(companyApiSourceRoot) : [];
const forbiddenCompanyApiSource = [
  /\bhyper_stigmergy::/,
  /\bConsoleState\b/,
  /\bEnhancedPersonalAgent\b/,
  /\bcrate::(?:personal|tools)\b/,
];
for (const file of companyApiSourceFiles) {
  const source = readFileSync(file, "utf8");
  const match = forbiddenCompanyApiSource.find((pattern) => pattern.test(source));
  if (match) failures.push(`company-os-api source coupling ${match} in ${relative(root, file)}`);
}

// System-dynamics safety: learned advice may shape context, but it must never
// become an input to the transactional authority predicate. Tests may seed
// advisory rows to prove non-interference, so this check intentionally scans
// production code only.
const canonicalAdmissionPath = join(root, "crates/company-os-core/src/task_admission.rs");
const canonicalAdmissionSource = readFileSync(canonicalAdmissionPath, "utf8");
const canonicalAdmissionProduction = canonicalAdmissionSource.split("#[cfg(test)]", 1)[0];
const forbiddenAdmissionAuthoritySource = [
  // `company_flywheel_admission_overrides` is deliberately excluded: unlike
  // selector/calibration evidence, the append-only operator hold ledger is a
  // canonical admission input.
  /\bcompany_flywheel_(?!admission_overrides\b)/,
  /\b(?:flywheel_selector|flywheel_calibration)\b/,
  /\b(?:company_skills|self_improvement_(?:proposals|applies|skills)|trace_skill_promotions)\b/,
  /\b(?:CASS|SkillBank|apply_skill_credit|update_skill_outcomes)\b/,
  /\bcrate::(?:cass|personal|skill)\b/,
];
if (!forbiddenAdmissionAuthoritySource[0].test("FROM company_flywheel_selection_decisions")) {
  failures.push("canonical admission Flywheel-table guard does not match real advisory table names");
}
if (forbiddenAdmissionAuthoritySource[0].test("FROM company_flywheel_admission_overrides")) {
  failures.push("canonical admission Flywheel-table guard rejects the authoritative operator-hold ledger");
}
for (const pattern of forbiddenAdmissionAuthoritySource) {
  if (pattern.test(canonicalAdmissionProduction)) {
    failures.push(`canonical task admission consumes advisory/learned state: ${pattern}`);
  }
}

// The selector may compare task-declared skill refs with active-agent declared
// capabilities. It may not silently close the loop by reading promoted skills,
// calibration outcomes, or legacy CASS credit inside ranking.
const flywheelSelectorSource = readFileSync(join(root, "src/company_os/flywheel_selector.rs"), "utf8");
const selectorScoreStart = flywheelSelectorSource.indexOf("fn required_skills");
const selectorScoreEnd = flywheelSelectorSource.indexOf("async fn recommendations");
if (selectorScoreStart < 0 || selectorScoreEnd <= selectorScoreStart) {
  failures.push("flywheel selector scoring boundary could not be located");
} else {
  const selectorScoringSource = flywheelSelectorSource.slice(selectorScoreStart, selectorScoreEnd);
  const forbiddenLearnedSelectorSource = [
    /\bcompany_skills\b/,
    /\bself_improvement_skills\b/,
    /\btrace_skill_promotions\b/,
    /\bflywheel_calibration\b/,
    /\b(?:CASS|SkillBank|apply_skill_credit|update_skill_outcomes)\b/,
    /\bcrate::(?:cass|personal|skill)\b/,
  ];
  for (const pattern of forbiddenLearnedSelectorSource) {
    if (pattern.test(selectorScoringSource)) {
      failures.push(`flywheel scoring consumes learned/calibration state: ${pattern}`);
    }
  }
}

// Calibration remains a read-only shadow observer. Test fixtures legitimately
// insert outcomes, so exclude the test module from this mutation guard.
const flywheelCalibrationSource = readFileSync(join(root, "src/company_os/flywheel_calibration.rs"), "utf8");
const flywheelCalibrationProduction = flywheelCalibrationSource.split("#[cfg(test)]", 1)[0];
if (/\b(?:INSERT\s+INTO|UPDATE\s+[A-Za-z_]|DELETE\s+FROM)\b/i.test(flywheelCalibrationProduction)) {
  failures.push("flywheel calibration production path mutates runtime state");
}

// Shadow evaluation is evidence, never an authority input. The live GET
// behavior test proves the report does not mutate these surfaces; this guard
// prevents a later consumer from quietly closing the loop in production.
const shadowEvaluationAuthorityConsumers = [
  "crates/company-os-core/src/task_admission.rs",
  "src/company_os/flywheel_selector.rs",
  "src/company_os/claim_preparation.rs",
  "src/company_os/bead_outbox.rs",
  "src/company_os/trace_skill_promotion.rs",
];
const forbiddenShadowEvaluationInputs = [
  /\bflywheel_calibration\b/,
  /\bhsm\.flywheel\.shadow-(?:calibration|policy)\b/,
  /\brandomizedEvaluation\b/,
];
for (const path of shadowEvaluationAuthorityConsumers) {
  const source = readFileSync(join(root, path), "utf8").split("#[cfg(test)]", 1)[0];
  for (const pattern of forbiddenShadowEvaluationInputs) {
    if (pattern.test(source)) {
      failures.push(`shadow evaluation feeds authority surface ${path}: ${pattern}`);
    }
  }
}

// The near-tie canary may choose an advisory selection inside the immutable
// safe slate, but it must never become an input to downstream authority. Every
// claim/admission/execution/promotion lane independently re-attests canonical
// state and remains unaware of the canary control ledger.
const canaryForbiddenAuthorityConsumers = [
  "crates/company-os-core/src/task_admission.rs",
  "src/company_os/claim_preparation.rs",
  "src/company_os/bead_outbox.rs",
  "src/company_os/trace_skill_promotion.rs",
  "src/company_os/extension_host_dispatch.rs",
];
for (const path of canaryForbiddenAuthorityConsumers) {
  const source = readFileSync(join(root, path), "utf8").split("#[cfg(test)]", 1)[0];
  if (/exploration_canary|randomized_canary|near_tie_canary|canary_controls/.test(source)) {
    failures.push(`exploration canary feeds downstream authority surface ${path}`);
  }
}

// Gate 6/7 shrink-only ratchet. These are the remaining canonical composition
// edges to the historical EnhancedPersonalAgent loop. New files and growth are
// forbidden while the recorded callers migrate onto the small agent crates.
// Counts exclude whole-line comments (2026-10-14), so prose cannot spend or
// pad a budget; budgets were lowered to those comment-free counts then.
const legacyPersonalEdgeBudgets = new Map([
  ["src/bin/hsm_console.rs", 1],
  ["src/console/mod.rs", 4],
  ["src/company_os/company_ralph.rs", 4],
  ["src/company_os/http_companies.rs", 1],
  ["src/company_os/http_ops.rs", 2],
  ["src/company_os/http_worker.rs", 4],
  ["src/company_os/mod.rs", 4],
  ["src/company_os/native_runtime_adapter.rs", 6],
  // Diagnostic-only projector: these reads expose legacy providers, tools,
  // and home-scoped catalogs in the redacted composition manifest. They do
  // not dispatch the historical loop and remain under the shrink-only ratchet.
  ["src/company_os/runtime_composition.rs", 4],
  ["src/company_os/trace_router.rs", 2],
]);
const canonicalCompositionFiles = [
  join(root, "src/bin/hsm_console.rs"),
  join(root, "src/console/mod.rs"),
  ...rustFiles(join(root, "src/company_os")),
];
const legacyPersonalEdges = {};
for (const file of canonicalCompositionFiles) {
  const path = relative(root, file);
  const source = stripRustLineComments(readFileSync(file, "utf8"));
  const count = (source.match(/\b(?:crate::personal|hyper_stigmergy::personal|EnhancedPersonalAgent)\b/g) ?? []).length;
  if (count === 0) continue;
  legacyPersonalEdges[path] = count;
  const budget = legacyPersonalEdgeBudgets.get(path);
  if (budget === undefined) {
    failures.push(`new canonical edge to historical personal-agent loop: ${path} (${count})`);
  } else if (count > budget) {
    failures.push(`canonical personal-agent edges grew in ${path}: ${count} > ${budget}`);
  }
}

for (const packageName of [
  "hsm-agent-adapters",
  "hsm-agent-context",
  "hsm-agent-core",
  "hsm-agent-runtime",
  "hsm-agent-tools",
  "hsm-agent-transport",
]) {
  const packageEntry = metadataPackages.find((entry) => entry.name === packageName);
  const forbidden = (packageEntry?.dependencies ?? [])
    .filter((dependency) => dependency.kind === null && dependency.name.startsWith("company-os-"))
    .map((dependency) => dependency.name);
  if (forbidden.length) {
    failures.push(`${packageName} depends upward on Company OS: ${forbidden.join(", ")}`);
  }
}

const ownershipFacades = [
  ["src/company_os/identity.rs", /^\s*pub use company_os_core::identity::\*;\s*$/m],
  ["src/company_os/runtime_policy.rs", /^\s*pub use company_os_core::runtime_policy::\*;\s*$/m],
  ["src/company_os/task_admission.rs", /^\s*pub use company_os_core::task_admission::\*;\s*$/m],
  ["src/company_os/tenant.rs", /^\s*pub use company_os_core::tenant::\*;\s*$/m],
  ["src/company_os/worker_lane.rs", /^\s*pub use company_os_api::worker_lane::\*;\s*$/m],
  ["crates/company-os-api/src/tasks.rs", /^\s*pub use hsm_api_contract::tasks::\*;\s*$/m],
  ["crates/company-os-api/src/worker_events.rs", /^\s*pub use hsm_api_contract::worker_events::\*;\s*$/m],
];
for (const [path, delegation] of ownershipFacades) {
  const source = existsSync(join(root, path)) ? readFileSync(join(root, path), "utf8") : "";
  if (!delegation.test(source)) failures.push(`${path} is not an executable ownership re-export`);
}

const codingWorkerAdapter = readFileSync(join(root, "src/company_os/coding_worker_adapter.rs"), "utf8");
const codingWorkerRuntime = readFileSync(join(root, "src/company_os/coding_worker_runtime.rs"), "utf8");
const httpWorker = readFileSync(join(root, "src/company_os/http_worker.rs"), "utf8");
const httpApi = readFileSync(join(root, "src/company_os/http_api.rs"), "utf8");
const httpCompanies = readFileSync(join(root, "src/company_os/http_companies.rs"), "utf8");
if (!/orchestrator:\s*WorkerRunOrchestrator/.test(codingWorkerAdapter)) {
  failures.push("production coding-worker adapter does not own an API WorkerRunOrchestrator");
}
if (!/AdapterSession::new_with_lane/.test(codingWorkerRuntime)) {
  failures.push("production coding-worker runtime does not bind lane policy through company-os-api");
}
if (!/ExecuteTaskWorkerRequest as ExecuteTaskWorkerBody/.test(httpWorker)) {
  failures.push("live execute-worker HTTP body is not owned by company-os-api");
}
if (!/company_os_api::http::EXECUTE_WORKER_PATH/.test(httpWorker)
    || !/company_os_api::http::COMPANY_RUNTIME_CHAT_PATH/.test(`${httpApi}\n${httpCompanies}`)) {
  failures.push("live Company OS routers do not consume API-owned route contracts");
}

const consoleCompanyProxyPath = join(root, "web/company-console/app/api/company/[[...path]]/route.ts");
const consoleCompanyProxy = existsSync(consoleCompanyProxyPath)
  ? readFileSync(consoleCompanyProxyPath, "utf8")
  : "";
if (!/\bawait fetch\(\s*dest\b/.test(consoleCompanyProxy)) {
  failures.push("Company Console company route is not an HTTP API client");
}

const consoleReplyRoute = readFileSync(join(root, "web/company-console/app/api/agent-chat-reply/route.ts"), "utf8");
const consoleStreamRoute = readFileSync(join(root, "web/company-console/app/api/agent-chat-reply/stream/route.ts"), "utf8");
const consoleStreamServer = readFileSync(join(root, "web/company-console/app/lib/agent-chat-stream-server.ts"), "utf8");
const consoleChatServer = readFileSync(join(root, "web/company-console/app/lib/agent-chat-server.ts"), "utf8");
const consoleChatIntegrations = readFileSync(join(root, "web/company-console/app/lib/agent-chat-integrations.ts"), "utf8");
const consoleChatRuntime = readFileSync(join(root, "web/company-console/app/lib/agent-chat-runtime.ts"), "utf8");
const consoleCanonicalWorker = readFileSync(join(root, "web/company-console/app/lib/canonical-worker-dispatch.ts"), "utf8");
const consoleSkillRoute = readFileSync(join(root, "web/company-console/app/api/skill-run/route.ts"), "utf8");
const consoleCouncilRoute = readFileSync(join(root, "web/company-console/app/api/council/deliberate/route.ts"), "utf8");
const consoleInteractionRoute = readFileSync(join(root, "web/company-console/app/api/agent-runs/interaction/route.ts"), "utf8");
const consoleAppRoot = join(root, "web/company-console/app");
const legacyContinualModule = join(consoleAppRoot, "lib/agent-chat-continual-stack.ts");
const consoleContinualImporters = sourceFiles(consoleAppRoot, [".ts", ".tsx", ".mjs"])
  .filter((path) => path !== legacyContinualModule)
  .filter((path) => /agent-chat-continual-stack/.test(readFileSync(path, "utf8")))
  .map((path) => relative(root, path));
if (consoleContinualImporters.length > 0) {
  failures.push(
    `Company Console app retains import edges to the legacy continual runtime: ${consoleContinualImporters.join(", ")}`,
  );
}
for (const [path, source] of [
  ["agent-chat reply route", consoleReplyRoute],
  ["agent-chat stream route", consoleStreamRoute],
]) {
  if (!/companyId, taskId, and persona required/.test(source)) {
    failures.push(`${path} does not require Company OS scope`);
  }
  if (/readAgentChatBackend/.test(source)) {
    failures.push(`${path} retains a direct provider fallback`);
  }
}
if (/readAgentChatBackend\s*\(/.test(consoleStreamServer) || /process\.cwd\s*\(/.test(consoleStreamServer)) {
  failures.push("Company Console stream server retains a provider or local-tool runtime bypass");
}
if ([consoleReplyRoute, consoleStreamRoute, consoleStreamServer, consoleChatServer, consoleChatIntegrations]
    .some((source) => /finalizeAgentChatContinualStack|agent-chat-continual-stack/.test(source))) {
  failures.push("Company Console AgentChat retains a live edge to the legacy Ax/continual runtime");
}
if (/executeSkillLlmFlow|tryOpenCodeEscalation|openCodeEscalationEnabled|runOperatorAxGateTurn|operatorChatAxGateEnabled/.test(consoleChatServer)
    || /\$\{OR_BASE\}\/chat\/completions/.test(consoleChatServer)
    || /node:child_process|execFile\s*\(|buildIntelContextPrefix|collectPersonaSidecarRunEvidence/.test(consoleChatServer)) {
  failures.push("Company Console agent-chat server retains a direct model/agent execution loop");
}
if (/node:child_process|spawnSync\s*\(|company-os-persona-sidecar-dependencies/.test(consoleChatRuntime)) {
  failures.push("Company Console runtime snapshot retains a local process probe");
}
if (/readOpenRouterApiKey|OPENROUTER|OR_BASE|\/chat\/completions/.test(consoleCouncilRoute)
    && !/readCompanyRuntimeChatBackend/.test(consoleCouncilRoute)) {
  failures.push("Company Console council route retains direct provider execution");
}
if (/HSM_EXECUTOR_URL|HSM_EXECUTOR_CONTROL_TOKEN|\/elicit\/respond\//.test(consoleInteractionRoute)) {
  failures.push("Company Console interaction route calls the executor directly");
}
if (/HSM_EXECUTOR_URL/.test(consoleCanonicalWorker)) {
  failures.push("Company Console probes the executor directly instead of Company OS");
}
if (!/dispatchSkillToWorker/.test(consoleSkillRoute) || /OPENROUTER|OLLAMA_URL|HSM_EXECUTOR_URL/.test(consoleSkillRoute)) {
  failures.push("Company Console skill route is not isolated to the Company OS worker API client");
}

const report = {
  schema: inventory.schema,
  inventory_rows: inventoryRows,
  inventory_categories: Object.keys(inventory.inventories ?? {}).length,
  rust_binaries: rustBins.length,
  core_direct_dependencies: coreDependencies,
  core_public_types: corePublicTypes,
  adapter_direct_dependencies: adapterDependencies,
  adapter_internal_dependencies: adapterCrateDependencies,
  adapter_public_traits: adapterPublicTraits,
  runtime_workspace_dependencies: runtimeWorkspaceDependencies,
  cli_workspace_dependencies: cliWorkspaceDependencies,
  company_core_direct_dependencies: companyCoreDependencies,
  company_api_direct_dependencies: companyApiDependencies,
  api_contract_direct_dependencies: apiContractDependencies,
  company_core_source_files: companyCoreSourceFiles.length,
  company_api_source_files: companyApiSourceFiles.length,
  api_contract_source_files: apiContractSourceFiles.length,
  forbidden_default_adapter_packages: resolvedForbiddenDefaultAdapters,
  legacy_personal_agent_edges: legacyPersonalEdges,
  retirement_as_of: today ? today.toISOString().slice(0, 10) : null,
  // Ranked so a reviewer sees which duplicates keep buying time, not just that
  // some did. A row that appears here repeatedly across commits is the signal.
  retirement_slippage_days: Object.fromEntries(
    Object.entries(retirementSlippage).sort((a, b) => b[1] - a[1]),
  ),
  retirement_warnings: warnings,
  failures,
  passed: failures.length === 0,
};
process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
process.exit(failures.length === 0 ? 0 : 1);
