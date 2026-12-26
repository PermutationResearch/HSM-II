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
  assert.ok(pulseStart >= 0 && pulseEnd > pulseStart, "desktop pulse decision must exist");
  const pulseDecision = desktop.slice(pulseStart, pulseEnd);
  const createTaskStart = tasks.indexOf("pub(crate) async fn create_task_tx(");
  const createTaskEnd = tasks.indexOf("\n}\n", createTaskStart);
  assert.ok(createTaskStart >= 0 && createTaskEnd > createTaskStart, "task entrypoint must exist");
  const createTaskTx = tasks.slice(createTaskStart, createTaskEnd);
  const insertStart = tasks.indexOf("async fn insert_task_tx(");
  const insertEnd = tasks.indexOf("\n}\n", insertStart);
  assert.ok(insertStart >= 0 && insertEnd > insertStart, "task insertion must exist");
  const insertTaskTx = tasks.slice(insertStart, insertEnd);

  assert.doesNotMatch(page, /\/companies\/\$\{companyId\}\/tasks/);
  assert.doesNotMatch(page, /task_id:\s*taskId/);
  assert.doesNotMatch(pulseDecision, /self\.url\(["']tasks["']\)/);
  assert.doesNotMatch(pulseDecision, /["']task_id["']:\s*task_id/);
  // Acceptance creates the task through the canonical entrypoint, on the same
  // transaction as the decision receipt, rather than re-implementing creation.
  assert.match(backend, /super::http_tasks::create_task_tx\(\s*&mut tx,/);
  assert.doesNotMatch(backend, /next_task_display_number_tx/);
  // Follow the actor-selected assignment path through the shared insert.
  assert.match(
    createTaskTx,
    /insert_task_tx\(\s*tx,\s*company_id,\s*actor,\s*governance,\s*body,\s*Assignment::ChosenByActor,?\s*\)\s*\.await/,
  );
  assert.match(insertTaskTx, /let display_n = next_task_display_number_tx\(tx, company_id\)/);
  assert.match(
    insertTaskTx,
    /INSERT INTO tasks [\s\S]*\.bind\(display_n\)[\s\S]*\.fetch_one\(&mut \*\*tx\)/,
  );
  assert.match(backend, /record_governed_receipt_returning_id_tx/);
  assert.match(backend, /revalidate_mutation_admission_tx/);
});
