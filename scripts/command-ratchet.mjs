#!/usr/bin/env node

// Migration ceiling and receipt-usage enforcement for the command registry.

import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import process from "node:process";

const ROOT = resolve(process.cwd());
const DEFAULT_CONFIG = "config/company-os-command-ratchets.v1.json";

/** A command whose behavior has moved to typed operations. */
export function isOperationMigrated(command) {
  return (command.execution ?? []).length > 0;
}

/**
 * Migration debt, measured where the debt actually lives.
 *
 * A compatibility wrapper that resolves to typed operations is *supposed* to
 * read `delegated` at the wrapper level: it is an argument and exit-code
 * adapter, and registry validation already forbids delegated timeout, retry,
 * idempotency, authority, and approval on every typed operation. Counting such
 * a wrapper as unresolved delegation made the ceilings blind to exactly the
 * migration the protocol asks for — a fully migrated command still scored in
 * five of eight categories, so operation-level progress could never move a
 * number. The delegated ceilings therefore count only commands that have not
 * been operation-migrated.
 */
export function measureRegistry(registry) {
  const commands = registry.commands ?? [];
  const unmigrated = commands.filter((command) => !isOperationMigrated(command));
  return {
    script_owned: commands.filter((command) => command.migration?.status === "script-owned").length,
    delegated_authority: unmigrated.filter((command) => command.authority === "delegated").length,
    implementation_managed_retry: unmigrated.filter(
      (command) => command.retry_policy?.strategy === "implementation-managed",
    ).length,
    delegated_timeout: unmigrated.filter((command) => command.timeout?.mode === "delegated").length,
    delegated_approval: unmigrated.filter((command) => command.approval_class === "delegated").length,
    delegated_idempotency: unmigrated.filter(
      (command) => command.idempotency?.mode === "delegated",
    ).length,
    commands_without_receipts: commands.filter((command) => command.receipt_schema === "none").length,
    compatibility_wrappers_without_parity: commands.filter(
      (command) =>
        command.classification === "compatibility-wrapper" &&
        (!command.migration?.parity_test || command.migration.parity_test.length === 0),
    ).length,
  };
}

/**
 * Coverage that should grow. Reported beside the ceilings so a reviewer can
 * see migration moving forward, not only debt failing to move backward.
 * `compareRatchet` ignores keys absent from the baselines, so these are
 * progress signals and never gates.
 */
export function measureCoverage(registry) {
  const commands = registry.commands ?? [];
  const migrated = commands.filter(isOperationMigrated);
  return {
    operation_migrated_commands: migrated.length,
    typed_operations: migrated.reduce((total, command) => total + command.execution.length, 0),
  };
}

export function compareRatchet(measured, baselines) {
  return Object.entries(baselines).flatMap(([key, ceiling]) => {
    const actual = measured[key];
    if (typeof actual !== "number") return [`missing measurement: ${key}`];
    return actual > ceiling
      ? [`${key} increased from ceiling ${ceiling} to ${actual}`]
      : [];
  });
}

/**
 * A ratchet is a ceiling, not a mutable permission to hide debt. When CI has
 * a base revision, a branch may lower a ceiling as debt falls, but it may not
 * raise or silently remove a category in the same change that changes the
 * implementation.
 */
export function compareBaselineToBase(current, base) {
  const failures = [];
  for (const [key, ceiling] of Object.entries(current)) {
    if (!Object.hasOwn(base, key)) {
      failures.push(`ratchet category ${key} has no baseline on the base revision`);
    } else if (typeof ceiling !== "number" || typeof base[key] !== "number") {
      failures.push(`ratchet category ${key} must have numeric ceilings on both revisions`);
    } else if (ceiling > base[key]) {
      failures.push(`ratchet ceiling ${key} increased from base ${base[key]} to ${ceiling}`);
    }
  }
  for (const key of Object.keys(base)) {
    if (!Object.hasOwn(current, key)) {
      failures.push(`ratchet category ${key} was removed from the current baseline`);
    }
  }
  return failures;
}

export function configuredLedgerDatabaseUrl(environment = process.env) {
  const explicit = environment.HSM_COMMAND_LEDGER_DATABASE_URL?.trim();
  if (explicit) return explicit;

  const laneNames = [
    "HSM_COMPANY_OS_DATABASE_URL",
    "HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL",
    "HSM_COMPANY_OS_EXECUTOR_DATABASE_URL",
    "HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL",
    "HSM_COMPANY_OS_READ_ONLY_DATABASE_URL",
  ];
  if (laneNames.every((name) => environment[name]?.trim())) {
    return environment.HSM_COMPANY_OS_DATABASE_URL.trim();
  }
  return null;
}

const DATABASE_USAGE_QUERY = `
WITH status_counts AS (
  SELECT legacy_path, status, count(*)::integer AS status_count
  FROM public.company_command_execution_receipts
  GROUP BY legacy_path, status
), usage AS (
  SELECT legacy_path,
         sum(status_count)::integer AS invocations,
         jsonb_object_agg(status, status_count ORDER BY status) AS statuses
  FROM status_counts
  GROUP BY legacy_path
), command_ids AS (
  SELECT legacy_path, jsonb_agg(command_id ORDER BY command_id) AS command_ids
  FROM (
    SELECT DISTINCT legacy_path, command_id
    FROM public.company_command_execution_receipts
  ) distinct_commands
  GROUP BY legacy_path
)
SELECT COALESCE(
  jsonb_agg(
    jsonb_build_object(
      'legacy_path', usage.legacy_path,
      'invocations', usage.invocations,
      'statuses', usage.statuses,
      'command_ids', command_ids.command_ids
    ) ORDER BY usage.legacy_path
  ),
  '[]'::jsonb
)
FROM usage
JOIN command_ids USING (legacy_path);
`;

function queryPostgres(databaseUrl, query = DATABASE_USAGE_QUERY) {
  return execFileSync(
    "psql",
    ["-X", "-qAt", "-v", "ON_ERROR_STOP=1", "-c", query, databaseUrl],
    { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
  );
}

export function readDatabaseUsage(databaseUrl, runQuery = queryPostgres) {
  if (!databaseUrl?.trim()) return [];
  const raw = runQuery(databaseUrl, DATABASE_USAGE_QUERY).trim();
  const usage = JSON.parse(raw || "[]");
  if (!Array.isArray(usage)) throw new Error("command ledger usage query returned a non-array");
  return usage;
}

export function readConfiguredUsage(
  receiptDirectory,
  environment = process.env,
  runQuery = queryPostgres,
) {
  const databaseUrl = configuredLedgerDatabaseUrl(environment);
  return databaseUrl
    ? readDatabaseUsage(databaseUrl, runQuery)
    : readUsage(receiptDirectory);
}

export function readUsage(receiptDirectory) {
  const byPath = new Map();
  if (!existsSync(receiptDirectory)) return [];
  for (const name of readdirSync(receiptDirectory).filter((entry) => entry.endsWith(".json"))) {
    const receipt = JSON.parse(readFileSync(join(receiptDirectory, name), "utf8"));
    if (!receipt.legacy_path) continue;
    const current = byPath.get(receipt.legacy_path) ?? {
      legacy_path: receipt.legacy_path,
      invocations: 0,
      statuses: {},
      command_ids: new Set(),
    };
    current.invocations += 1;
    current.statuses[receipt.status] = (current.statuses[receipt.status] ?? 0) + 1;
    current.command_ids.add(receipt.command_id);
    byPath.set(receipt.legacy_path, current);
  }
  return [...byPath.values()]
    .map((entry) => ({
      legacy_path: entry.legacy_path,
      invocations: entry.invocations,
      statuses: entry.statuses,
      command_ids: [...entry.command_ids].sort(),
    }))
    .sort((left, right) => left.legacy_path.localeCompare(right.legacy_path));
}

function loadJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

function main() {
  const configPath = resolve(ROOT, process.argv[2] ?? DEFAULT_CONFIG);
  const config = loadJson(configPath);
  const registryPath = resolve(ROOT, config.registry);
  const registry = loadJson(registryPath);
  const measured = measureRegistry(registry);
  const coverage = measureCoverage(registry);
  const failures = compareRatchet(measured, config.baselines);
  const usageDirectory = resolve(
    ROOT,
    process.env.HSM_COMMAND_RECEIPT_DIR ?? "runs/command-receipts",
  );
  const baseRef = process.env.HSM_COMMAND_RATCHET_BASE_REF
    ?? (process.env.GITHUB_BASE_REF ? `origin/${process.env.GITHUB_BASE_REF}` : null)
    ?? (process.env.GITHUB_EVENT_BEFORE && !/^0+$/.test(process.env.GITHUB_EVENT_BEFORE)
      ? process.env.GITHUB_EVENT_BEFORE
      : null);
  const baselineFailures = [];
  if (baseRef) {
    const currentConfigRelative = relative(ROOT, configPath);
    try {
      const baseConfig = JSON.parse(execFileSync(
        "git",
        ["show", `${baseRef}:${currentConfigRelative}`],
        { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
      ));
      baselineFailures.push(...compareBaselineToBase(config.baselines, baseConfig.baselines ?? {}));
    } catch (error) {
      baselineFailures.push(
        `could not load command ratchet baseline from ${baseRef}: ${error.message}`,
      );
    }
  }
  const report = {
    schema: "hsm.company_os.command_ratchet_report.v1",
    registry: config.registry,
    measured,
    coverage,
    ceilings: config.baselines,
    compatibility_usage: readConfiguredUsage(usageDirectory),
    failures: [...failures, ...baselineFailures],
  };
  console.log(JSON.stringify(report, null, 2));
  if (failures.length > 0) process.exitCode = 1;
}

if (import.meta.url === `file://${process.argv[1]}`) main();
