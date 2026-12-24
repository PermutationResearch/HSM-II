#!/usr/bin/env node

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import test from "node:test";
import { dirname, join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");
const script = resolve(root, "scripts/company-os-mutation-receipt-coverage.mjs");

// The tests only read these reports, and nothing changes the tree between them, so each report is
// made once.
const reports = new Map();
function run(...args) {
  const key = args.join(" ");
  if (!reports.has(key))
    reports.set(
      key,
      JSON.parse(
        execFileSync("node", [script, ...args], {
          cwd: root,
          encoding: "utf8",
          maxBuffer: 64 * 1024 * 1024,
        }),
      ),
    );
  return reports.get(key);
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

test("compiled analytics envelope admission retains each mutation receipt", () => {
  const result = run();
  for (const path of [
    "/api/company/companies/:company_id/governed-analytics/compile",
    "/api/company/companies/:company_id/governed-analytics/queries/:query_key/versions/:query_version/review",
    "/api/company/companies/:company_id/governed-analytics/certifications",
    "/api/company/companies/:company_id/governed-analytics/certifications/:certificate_id/deprecate",
  ]) {
    const route = result.routes.find((row) => row.method === "POST" && row.path === path);
    assert.ok(route, `envelope-admitted route missing from receipt inventory: ${path}`);
    assert.equal(route.carries_receipt, true, `governed receipt missing: ${path}`);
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
      /^record_snapshot -> record_snapshot_inner -> receipt$/,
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
    const originalInventory = inspect();
    assert.equal(
      candidate(originalInventory)?.carries_receipt,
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
    assert.equal(
      unreceipted.summary.missing_receipt,
      originalInventory.summary.missing_receipt + 1,
    );
    assert.ok(unreceipted.ratchet_errors.some((error) => error.includes(path)));
    const refusal = spawnSync(
      process.execPath,
      [join(fixture, "scripts/company-os-mutation-receipt-coverage.mjs"), "--check", "--summary"],
      { cwd: fixture, encoding: "utf8" },
    );
    assert.equal(refusal.status, 1, "the public --check gate must reject the removed receipt");
    assert.ok(
      JSON.parse(refusal.stdout).ratchet_errors.some((error) => error.includes(path)),
      "the public rejection must identify this removed receipt independently of existing debt",
    );
    writeFileSync(sourcePath, source);
    const restored = inspect();
    assert.equal(candidate(restored)?.carries_receipt, true, "restoring the fix restores coverage");
    assert.equal(restored.summary.missing_receipt, originalInventory.summary.missing_receipt);
    assert.deepEqual(restored.ratchet_errors, originalInventory.ratchet_errors);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});

test("grouped module imports preserve a missing receipt beside an unrelated store", () => {
  const fixture = mkdtempSync(join(tmpdir(), "hsm-receipt-module-identity-"));
  try {
    const put = (path, source) => {
      const target = join(fixture, path);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, source);
    };
    const rows = ["a", "b"].map((name) => ({
      method: "POST",
      path: `/api/company/${name}`,
      handler: `run_${name}`,
      file: `src/company_os/${name}/http.rs`,
    }));
    put(
      "scripts/company-os-mutation-auth-inventory.mjs",
      `console.log(${JSON.stringify(JSON.stringify({ routes: rows }))})`,
    );
    put(
      "config/company-os-mutation-receipt-baseline.json",
      JSON.stringify({
        handler_owned_routes_baseline: 2,
        receipt_writer_baseline: 1,
        missing_receipt_baseline: 1,
      }),
    );
    mkdirSync(join(fixture, "migrations"));
    for (const name of ["a", "b"]) {
      put(
        `src/company_os/${name}/http.rs`,
        `
        use super::{store::{self, Admission}, OTHER};
        async fn run_${name}(tx: &mut Tx) { store::admit(&mut tx).await; }
      `,
      );
      put(
        `src/company_os/${name}/store.rs`,
        `
        async fn admit(tx: &mut Tx) {
          revalidate_mutation_admission_tx(&mut tx).await;
          ${name === "b" ? "record_governed_receipt_tx(&mut tx).await;" : ""}
        }
      `,
      );
    }
    put("src/company_os/b/facade.rs", "pub use super::store::admit;");
    put(
      "src/company_os/b/http.rs",
      `
      use super::{facade as ledger, OTHER};
      async fn run_b(tx: &mut Tx) { ledger::admit(&mut tx).await; }
    `,
    );
    const original = readFileSync(script, "utf8");
    put("scripts/company-os-mutation-receipt-coverage.mjs", original);
    const inspect = () =>
      JSON.parse(
        execFileSync(
          process.execPath,
          [join(fixture, "scripts/company-os-mutation-receipt-coverage.mjs")],
          { cwd: fixture, encoding: "utf8" },
        ),
      );
    const assertIdentity = (result) => {
      assert.equal(
        result.summary.handler_owned_routes,
        2,
        "both module-qualified admission paths remain visible",
      );
      assert.equal(
        result.routes.find((row) => row.path.endsWith("/a"))?.carries_receipt,
        false,
        "store b must never supply a receipt to store a",
      );
      assert.equal(result.routes.find((row) => row.path.endsWith("/b"))?.carries_receipt, true);
      assert.deepEqual(result.ratchet_errors, []);
    };
    assertIdentity(inspect());
    // Replay the previous global-suffix lookup inside this isolated fixture.
    // The new unrelated store erases both admission paths under that resolver.
    const withoutFix = original.replace(
      /function moduleFunction\([\s\S]*?(?=\nfunction resolveAmbiguous)/,
      `function moduleFunction(pathSegments, name) {
        const suffix = pathSegments.filter((part) => !['crate', 'super', 'self'].includes(part)).join('/')
        const candidates = [...modulePaths].filter(([, path]) => path === suffix || path.endsWith('/' + suffix))
        return (candidates.length === 1 && fileFunctions.get(candidates[0][0])?.get(name)) || null
      }\n`,
    );
    assert.notEqual(withoutFix, original, "the resolver counterfactual must apply");
    put("scripts/company-os-mutation-receipt-coverage.mjs", withoutFix);
    const otherStore = join(fixture, "src/company_os/b/store.rs");
    const otherSource = readFileSync(otherStore, "utf8");
    rmSync(otherStore);
    assert.equal(
      inspect().routes.find((row) => row.path.endsWith("/a"))?.carries_receipt,
      false,
      "the old resolver sees the original store and its missing receipt before a second store is added",
    );
    writeFileSync(otherStore, otherSource);
    assert.equal(
      inspect().routes.find((row) => row.path.endsWith("/a")),
      undefined,
      "adding the unrelated store erases the original missing-receipt route under the old resolver",
    );
    assert.throws(
      () => assertIdentity(inspect()),
      /both module-qualified admission paths remain visible/,
    );
    put("scripts/company-os-mutation-receipt-coverage.mjs", original);
    assertIdentity(inspect());
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});
