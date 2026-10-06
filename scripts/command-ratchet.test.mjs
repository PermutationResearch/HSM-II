import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  compareRatchet,
  compareBaselineToBase,
  configuredLedgerDatabaseUrl,
  readConfiguredUsage,
  readDatabaseUsage,
  measureCoverage,
  measureRegistry,
  readUsage,
} from "./command-ratchet.mjs";

const baseline = {
  script_owned: 1,
  delegated_authority: 1,
  implementation_managed_retry: 1,
  delegated_timeout: 1,
  delegated_approval: 1,
  delegated_idempotency: 1,
  commands_without_receipts: 1,
  compatibility_wrappers_without_parity: 1,
};

test("migration measurements stay below the checked-in ceiling", () => {
  const registry = {
    commands: [
      {
        authority: "delegated",
        retry_policy: { strategy: "implementation-managed" },
        timeout: { mode: "delegated" },
        approval_class: "delegated",
        idempotency: { mode: "delegated" },
        receipt_schema: "none",
        classification: "compatibility-wrapper",
        migration: { status: "script-owned", parity_test: null },
      },
    ],
  };
  assert.deepEqual(compareRatchet(measureRegistry(registry), baseline), []);
});

test("operation-migrated commands stop counting as delegated debt", () => {
  const delegatedWrapper = {
    authority: "delegated",
    retry_policy: { strategy: "implementation-managed" },
    timeout: { mode: "delegated" },
    approval_class: "delegated",
    idempotency: { mode: "delegated" },
    receipt_schema: "hsm.company_os.command_execution_receipt.v1",
    classification: "compatibility-wrapper",
    migration: { status: "typed-implementation", parity_test: "scripts/x.test.sh" },
  };

  // Before its operations are typed, the wrapper is real migration debt.
  const beforeMigration = measureRegistry({ commands: [{ ...delegatedWrapper }] });
  assert.equal(beforeMigration.delegated_authority, 1);
  assert.equal(beforeMigration.delegated_timeout, 1);
  assert.equal(beforeMigration.delegated_idempotency, 1);
  assert.deepEqual(measureCoverage({ commands: [{ ...delegatedWrapper }] }), {
    operation_migrated_commands: 0,
    typed_operations: 0,
  });

  // Once it resolves to typed operations the delegation is the adapter shape,
  // not debt, and every delegated ceiling must fall.
  const migrated = {
    commands: [{ ...delegatedWrapper, execution: [{ id: "a" }, { id: "b" }] }],
  };
  const afterMigration = measureRegistry(migrated);
  assert.equal(afterMigration.delegated_authority, 0);
  assert.equal(afterMigration.implementation_managed_retry, 0);
  assert.equal(afterMigration.delegated_timeout, 0);
  assert.equal(afterMigration.delegated_approval, 0);
  assert.equal(afterMigration.delegated_idempotency, 0);
  assert.deepEqual(measureCoverage(migrated), {
    operation_migrated_commands: 1,
    typed_operations: 2,
  });
});

test("ratchet rejects every new unresolved category", () => {
  const measured = { ...baseline, script_owned: 2, commands_without_receipts: 2 };
  assert.deepEqual(compareRatchet(measured, baseline), [
    "script_owned increased from ceiling 1 to 2",
    "commands_without_receipts increased from ceiling 1 to 2",
  ]);
});

test("ratchet baselines may fall but never rise or disappear", () => {
  assert.deepEqual(
    compareBaselineToBase(
      { script_owned: 0, delegated_timeout: 1 },
      { script_owned: 1, delegated_timeout: 1 },
    ),
    [],
  );
  assert.deepEqual(
    compareBaselineToBase(
      { script_owned: 2, delegated_timeout: 1 },
      { script_owned: 1, delegated_timeout: 1 },
    ),
    ["ratchet ceiling script_owned increased from base 1 to 2"],
  );
  assert.deepEqual(
    compareBaselineToBase({ script_owned: 1 }, { script_owned: 1, delegated_timeout: 1 }),
    ["ratchet category delegated_timeout was removed from the current baseline"],
  );
});

test("usage telemetry is receipt-backed and excludes raw inputs", () => {
  const directory = mkdtempSync(join(tmpdir(), "hsm-command-usage-"));
  try {
    writeFileSync(
      join(directory, "one.json"),
      JSON.stringify({
        legacy_path: "scripts/company-os-pack",
        command_id: "company_os.pack.validate",
        status: "succeeded",
        argv: ["secret-value-must-not-escape"],
      }),
    );
    const usage = readUsage(directory);
    assert.deepEqual(usage, [
      {
        legacy_path: "scripts/company-os-pack",
        invocations: 1,
        statuses: { succeeded: 1 },
        command_ids: ["company_os.pack.validate"],
      },
    ]);
    assert.equal(JSON.stringify(usage).includes("secret-value"), false);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("database usage telemetry is aggregate-only and uses the explicit ledger", () => {
  let calledWith;
  const usage = readDatabaseUsage(
    "postgres://ledger",
    (url, query) => {
      calledWith = { url, query };
      return JSON.stringify([{
        legacy_path: "scripts/company_os_restore.sh",
        invocations: 2,
        statuses: { succeeded: 1, replayed: 1 },
        command_ids: ["company_os.database.restore"],
      }]);
    },
  );
  assert.deepEqual(usage[0], {
    legacy_path: "scripts/company_os_restore.sh",
    invocations: 2,
    statuses: { succeeded: 1, replayed: 1 },
    command_ids: ["company_os.database.restore"],
  });
  assert.equal(calledWith.url, "postgres://ledger");
  assert.match(calledWith.query, /company_command_execution_receipts/);
  assert.equal(calledWith.query.includes("input_digest"), false);

  assert.equal(
    configuredLedgerDatabaseUrl({ HSM_COMPANY_OS_DATABASE_URL: "operand" }),
    null,
  );
  const currentLanes = {
    HSM_COMPANY_OS_DATABASE_URL: "runtime-ledger",
    HSM_COMPANY_OS_EXECUTOR_DATABASE_URL: "executor-ledger",
    HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL: "reconciliation-ledger",
    HSM_COMPANY_OS_READ_ONLY_DATABASE_URL: "read-only-ledger",
  };
  assert.equal(configuredLedgerDatabaseUrl(currentLanes), null, "human exchange lane is required");
  assert.equal(
    configuredLedgerDatabaseUrl({
      ...currentLanes,
      HSM_COMPANY_OS_HUMAN_EXCHANGE_DATABASE_URL: "human-exchange-ledger",
    }),
    "runtime-ledger",
  );
  assert.equal(
    configuredLedgerDatabaseUrl({
      HSM_COMMAND_LEDGER_DATABASE_URL: "explicit-ledger",
      HSM_COMPANY_OS_DATABASE_URL: "operand",
    }),
    "explicit-ledger",
  );
  assert.deepEqual(
    readConfiguredUsage("unused", { HSM_COMMAND_LEDGER_DATABASE_URL: "ledger" }, () => "[]"),
    [],
  );
});
