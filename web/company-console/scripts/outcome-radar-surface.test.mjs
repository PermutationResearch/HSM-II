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
  const desktop = read("external/company-os-desktop/crates/engine/src/company_surfaces.rs");
  const pulseStart = desktop.indexOf("async fn decide_pulse");
  const pulseEnd = desktop.indexOf("async fn home", pulseStart);
  const pulseDecision = desktop.slice(pulseStart, pulseEnd);

  assert.doesNotMatch(page, /\/companies\/\$\{companyId\}\/tasks/);
  assert.doesNotMatch(page, /task_id:\s*taskId/);
  assert.doesNotMatch(pulseDecision, /self\.url\(["']tasks["']\)/);
  assert.doesNotMatch(pulseDecision, /["']task_id["']:\s*task_id/);
  assert.match(backend, /next_task_display_number_tx/);
  assert.match(backend, /record_governed_receipt_returning_id_tx/);
  assert.match(backend, /revalidate_mutation_admission_tx/);
});
