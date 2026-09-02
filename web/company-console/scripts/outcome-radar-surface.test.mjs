import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";

const root = new URL("../../..", import.meta.url);
const read = (path) => fs.readFileSync(new URL(path, root), "utf8");

test("outcome radar is a visible workspace surface", () => {
  const page = read("web/company-console/app/workspace/radar/page.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");

  assert.match(page, /Outcome Radar/);
  assert.match(page, /outcome-radar/);
  assert.match(page, /Create governed task/);
  assert.match(page, /decision/);
  assert.match(shell, /\/workspace\/radar/);
});

test("outcome radar keeps proposal and evidence boundaries explicit", () => {
  const page = read("web/company-console/app/workspace/radar/page.tsx");
  const backend = read("src/company_os/outcome_radar.rs");

  assert.match(page, /proposal-only/i);
  assert.match(page, /evidence_refs/);
  assert.match(backend, /company_os\.outcome_radar\.v1/);
  assert.match(backend, /outcome_radar_decision/);
  assert.match(backend, /composed_task_id IS NULL/);
});

test("outcome radar acceptance is one backend-owned governed transaction", () => {
  const page = read("web/company-console/app/workspace/radar/page.tsx");
  const backend = read("src/company_os/outcome_radar.rs");
  const tasks = read("src/company_os/http_tasks.rs");
  const desktop = read("external/company-os-desktop/crates/engine/src/company_surfaces.rs");
  const pulseStart = desktop.indexOf("async fn decide_pulse");
  const pulseEnd = desktop.indexOf("async fn home", pulseStart);
  const pulseDecision = desktop.slice(pulseStart, pulseEnd);
  const createTaskStart = tasks.indexOf("pub(crate) async fn create_task_tx(");
  const createTaskEnd = tasks.indexOf("\n}\n", createTaskStart);
  const createTaskTx = tasks.slice(createTaskStart, createTaskEnd);

  assert.doesNotMatch(page, /\/companies\/\$\{companyId\}\/tasks/);
  assert.doesNotMatch(page, /task_id:\s*taskId/);
  assert.doesNotMatch(pulseDecision, /self\.url\(["']tasks["']\)/);
  assert.doesNotMatch(pulseDecision, /["']task_id["']:\s*task_id/);
  // Acceptance creates the task through the canonical entrypoint, on the same
  // transaction as the decision receipt, rather than re-implementing creation.
  assert.match(backend, /super::http_tasks::create_task_tx\(\s*&mut tx,/);
  assert.doesNotMatch(backend, /next_task_display_number_tx/);
  // The canonical entrypoint is what guarantees display-number assignment.
  assert.notEqual(createTaskStart, -1);
  assert.match(createTaskTx, /next_task_display_number_tx\(tx, company_id\)/);
  assert.match(backend, /record_governed_receipt_returning_id_tx/);
  assert.match(backend, /revalidate_mutation_admission_tx/);
});
