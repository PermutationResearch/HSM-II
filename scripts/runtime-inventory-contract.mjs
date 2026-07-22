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
    if (!row.path || !existsSync(join(root, row.path))) {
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

let rustBins = [];
let corePackage = null;
let adaptersPackage = null;
let cliPackage = null;
let runtimePackage = null;
if (metadataResult.status === 0) {
  const metadata = JSON.parse(metadataResult.stdout);
  const rootPackage = metadata.packages.find((entry) => entry.name === "hyper-stigmergy");
  corePackage = metadata.packages.find((entry) => entry.name === "hsm-agent-core");
  adaptersPackage = metadata.packages.find((entry) => entry.name === "hsm-agent-adapters");
  cliPackage = metadata.packages.find((entry) => entry.name === "hsm-agent-cli");
  runtimePackage = metadata.packages.find((entry) => entry.name === "hsm-agent-runtime");
  rustBins = metadata.packages
    .flatMap((entry) => entry.targets)
    .filter((target) => target.kind.includes("bin"))
    .map((target) => target.src_path.split("/").at(-1))
    .sort();
}

const duplicateRustBins = rustBins.filter((file, index) => rustBins[index - 1] === file);
if (duplicateRustBins.length) {
  failures.push(`Cargo binary source basenames collide: ${duplicateRustBins.join(", ")}`);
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
}

const allowedCoreDependencies = new Set(["serde", "serde_json", "thiserror", "tokio"]);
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
  const source = readFileSync(file, "utf8");
  const match = forbiddenRuntimeSource.find((pattern) => pattern.test(source));
  if (match) {
    failures.push(`hsm-agent-runtime source coupling ${match} in ${relative(root, file)}`);
  }
}

const expectedCliWorkspaceDependencies = ["hsm-agent-core", "hsm-agent-runtime", "hsm-agent-transport"];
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
  failures,
  passed: failures.length === 0,
};
process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
process.exit(failures.length === 0 ? 0 : 1);
