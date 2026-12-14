#!/usr/bin/env node

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import test from "node:test";
import { dirname, join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const script = resolve(root, "scripts/company-os-mutation-receipt-coverage.mjs");

// These assertions read the same immutable checkout. Keep the unmodified
// CLI output for each argument list and give every assertion a fresh parse.
// Mutated fixture trees below still run their own CLI processes.
const reports = new Map();
function run(...args) {
  const key = JSON.stringify(args);
  if (!reports.has(key)) {
    reports.set(
      key,
      execFileSync("node", [script, ...args], {
        cwd: root,
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
      }),
    );
  }
  return JSON.parse(reports.get(key));
}

test("call-chain discovery never resolves Rust method calls as free functions", () => {
  const result = run("--self-test");
  assert.equal(result.ok, true);
  assert.deepEqual(result.calls, ["rollback", "record_governed_receipt_tx"]);
});

test("the checked receipt baseline matches the current route inventory", () => {
  const result = run("--check", "--summary");
  assert.equal(result.summary.ratchet_errors, 0);
  assert.equal(result.summary.handler_owned_routes, result.summary.handler_owned_routes_baseline);
  assert.equal(result.summary.carries_receipt, result.summary.receipt_writer_baseline);
  assert.equal(result.summary.missing_receipt, result.summary.missing_receipt_baseline);
});

test("SQL receipt wrappers are followed transitively for Gate selection", () => {
  const result = run();
  const route = result.routes.find(
    (row) => row.path === "/api/company/companies/:company_id/run-forks/:fork_id/select",
  );
  assert.ok(route);
  assert.equal(route.carries_receipt, true);
  assert.match(route.receipt_via, /select_winner_authenticated_tx/);
});

test("transaction-owning helper wrappers keep the external wake receipt visible", () => {
  const result = run();
  const route = result.routes.find(
    (row) => row.path === "/api/company/companies/:company_id/external-adapter/wake",
  );
  assert.ok(route);
  assert.equal(route.carries_receipt, true);
  assert.match(route.receipt_via, /dispatch_external_wake_with_admission/);
});

test("generic transaction helper keeps papercut receipts visible", () => {
  const result = run();
  for (const path of [
    "/api/company/companies/:company_id/papercuts",
    "/api/company/companies/:company_id/papercuts/:papercut_id/resolve",
    "/api/company/companies/:company_id/papercuts/:papercut_id/promote-task",
  ]) {
    const route = result.routes.find((row) => row.path === path);
    assert.ok(route, `route missing from receipt inventory: ${path}`);
    assert.equal(route.carries_receipt, true);
    assert.match(route.receipt_via, /^post_(papercut|resolve_papercut|promote_papercut)/);
  }
});

test("worker admission receipts remain visible through nested request wrappers", () => {
  const result = run();
  const route = result.routes.find(
    (row) => row.path === "/api/company/tasks/:task_id/execute-worker",
  );
  assert.ok(route, "worker route must stay in the governed inventory");
  assert.equal(route.carries_receipt, true);
  assert.match(route.receipt_via, /admitted_task_company_context_inner/);
});

test("the customer field outcome route writes a governed receipt", () => {
  const result = run();
  const route = result.routes.find(
    (row) =>
      row.path === "/api/company/companies/:company_id/customer-requests/:request_id/field-outcome",
  );
  assert.ok(route);
  assert.equal(route.carries_receipt, true);
  assert.equal(route.receipt_via, "attest_field_outcome");
});

test("non-atomic external routes are explicit and carry an authenticated intent receipt", () => {
  const baseline = JSON.parse(
    readFileSync(resolve(root, "config/company-os-mutation-receipt-baseline.json"), "utf8"),
  );
  const external = baseline.known_non_atomic_receipt_routes_current;
  assert.equal(external.length, 5);

  const result = run();
  const intentReceipt = /record_(dialogue_intent|successor_preparation_request)_tx/;
  for (const [path, receiptVia] of [
    ["/api/company/companies/:company_id/dialogue/sessions/:session_id/fork", intentReceipt],
    ["/api/company/companies/:company_id/dialogue/sessions/:session_id/ingest", intentReceipt],
    ["/api/company/companies/:company_id/dialogue/sessions/:session_id/rewind", intentReceipt],
    [
      "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/successor/prepare",
      intentReceipt,
    ],
    // The elicitation claim receipt commits before the executor call.
    [
      "/api/company/companies/:company_id/agent-runs/:run_id/interactions/:resume_token/respond",
      /claim_executor_elicitation_dispatch_tx/,
    ],
  ]) {
    const route = result.routes.find((row) => row.path === path);
    assert.ok(route, `route missing from receipt inventory: ${path}`);
    assert.equal(route.carries_receipt, true);
    assert.match(route.receipt_via, receiptVia);
  }
});

test("the named receipt debt is exactly the measured gap", () => {
  const baseline = JSON.parse(
    readFileSync(resolve(root, "config/company-os-mutation-receipt-baseline.json"), "utf8"),
  );
  const named = baseline.known_missing_receipt_routes_current
    .map((entry) => entry.split(" — ")[0])
    .sort();
  const missing = Object.values(run("--summary").missing_by_file).flat().sort();
  assert.deepEqual(
    missing,
    named,
    "every receipt gap must be named in the baseline, and only gaps",
  );
});

test("same-named receipt helpers resolve the way rustc resolves them", () => {
  const result = run();
  const cases = [
    // A private helper also defined in model_escalation.rs and background_jobs.rs.
    [
      "/api/company/companies/:company_id/agent-channel-messages/:message_id/ack",
      /acknowledge_tx -> insert_receipt_tx/,
    ],
    // `receipt` imported by an explicit `use super::decision_episodes_http::{..}`.
    [
      "/api/company/companies/:company_id/decision-episodes/:episode_id/executions",
      /^bind_execution -> receipt$/,
    ],
    // `receipt` defined privately in the handler's own module.
    [
      "/api/company/companies/:company_id/intelligence/enterprise-context/snapshots",
      /^record_snapshot -> receipt$/,
    ],
  ];
  for (const [path, via] of cases) {
    const route = result.routes.find((row) => row.path === path);
    assert.ok(route, `route missing from receipt inventory: ${path}`);
    assert.equal(route.carries_receipt, true, path);
    assert.match(route.receipt_via, via, path);
  }
});

test("a handler name shared by several modules is analysed in its registering file", () => {
  const result = run();
  const frame = result.routes.find(
    (row) =>
      row.method === "POST" &&
      row.path ===
        "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/:frame_id/successor",
  );
  assert.ok(frame, "workflow-frame successor must be in the receipt inventory");
  assert.equal(frame.handler_file, "src/company_os/workflow_frame_operations.rs");
  // Credited by its own SQL receipt function, not by improvement_episodes_http's
  // same-named `bind_successor`.
  assert.equal(frame.receipt_via, "bind_successor");
  assert.deepEqual(run("--summary").unresolved_handlers, []);
});

test("candidate publication receipt is required by the public coverage gate", () => {
  const fixture = mkdtempSync(join(tmpdir(), "hsm-candidate-receipt-gate-"));
  try {
    for (const path of [
      "scripts/company-os-mutation-auth-inventory.mjs",
      "scripts/company-os-mutation-receipt-coverage.mjs",
      "config/company-os-mutation-auth-classifications.json",
      "config/company-os-mutation-receipt-baseline.json",
      "crates/company-os-api/src/http.rs",
      "migrations",
      "src/console/mod.rs",
      "src/company_os",
    ]) {
      const target = join(fixture, path);
      mkdirSync(dirname(target), { recursive: true });
      cpSync(join(root, path), target, { recursive: true });
    }
    const inspect = () =>
      JSON.parse(
        execFileSync(
          process.execPath,
          [join(fixture, "scripts/company-os-mutation-receipt-coverage.mjs")],
          { cwd: fixture, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
        ),
      );
    const path = "/api/company/companies/:company_id/world/repairs/:episode_id/candidate";
    const candidate = (inventory) => inventory.routes.find((row) => row.path === path);
    assert.equal(
      candidate(inspect())?.carries_receipt,
      true,
      "the fixed candidate must carry its own receipt",
    );
    const sourcePath = join(fixture, "src/company_os/world_repairs/verification.rs");
    const source = readFileSync(sourcePath, "utf8");
    const withoutReceipt = source.replace(
      /    super::super::super::tool_catalog::record_governed_receipt_tx\([\s\S]*?"world_repair_candidate_bound"[\s\S]*?    \.await\?;/,
      "",
    );
    assert.notEqual(
      withoutReceipt,
      source,
      "receipt removal must apply to the public candidate handler",
    );
    writeFileSync(sourcePath, withoutReceipt);
    const unreceipted = inspect();
    assert.equal(
      candidate(unreceipted)?.carries_receipt,
      false,
      "a removed receipt must be detected",
    );
    assert.equal(unreceipted.summary.missing_receipt, 1);
    assert.ok(unreceipted.ratchet_errors.some((error) => error.includes(path)));
    const refusal = spawnSync(
      process.execPath,
      [join(fixture, "scripts/company-os-mutation-receipt-coverage.mjs"), "--check", "--summary"],
      { cwd: fixture, encoding: "utf8" },
    );
    assert.equal(refusal.status, 1, "the public --check gate must reject the removed receipt");
    writeFileSync(sourcePath, source);
    const restored = inspect();
    assert.equal(candidate(restored)?.carries_receipt, true, "restoring the fix restores coverage");
    assert.equal(restored.summary.missing_receipt, 0);
    assert.deepEqual(restored.ratchet_errors, []);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});
