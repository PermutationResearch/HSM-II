#!/usr/bin/env node

// Migration ceiling and receipt-usage enforcement for the command registry.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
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
  const report = {
    schema: "hsm.company_os.command_ratchet_report.v1",
    registry: config.registry,
    measured,
    coverage,
    ceilings: config.baselines,
    compatibility_usage: readUsage(usageDirectory),
    failures,
  };
  console.log(JSON.stringify(report, null, 2));
  if (failures.length > 0) process.exitCode = 1;
}

if (import.meta.url === `file://${process.argv[1]}`) main();
