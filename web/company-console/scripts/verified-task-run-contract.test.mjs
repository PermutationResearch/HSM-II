import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

test("verified task run projection defines envelope statuses and evidence contracts", () => {
  const source = read("web/company-console/app/lib/verified-task-run.ts");

  [
    "queued",
    "running",
    "blocked",
    "needs_approval",
    "succeeded",
    "failed",
  ].forEach((status) => {
    assert.match(source, new RegExp(`["']${status}["']`), `missing status ${status}`);
  });

  [
    "prompt",
    "plan",
    "actions",
    "command_output",
    "files_touched",
    "browser_proof",
    "harness_trace",
    "workflow_plan",
    "failure_reason",
    "final_summary",
    "approval_record",
  ].forEach((kind) => {
    assert.match(source, new RegExp(`["']${kind}["']`), `missing evidence kind ${kind}`);
  });

  assert.match(source, /buildVerifiedTaskRun/);
  assert.match(source, /missingEvidence/);
  assert.match(source, /whyTrustworthy/);
  assert.match(source, /harnessFlightRecords/);
  assert.match(source, /workflowPlans/);
  assert.match(source, /harness_trace/);
  assert.match(source, /company_workflow_plan/);
  assert.match(source, /buildHarnessFlightRecord/);
});

test("verified run timeline route renders trust, missing evidence, and mutation firewall copy", () => {
  const page = read("web/company-console/app/workspace/runs/[runId]/page.tsx");
  const index = read("web/company-console/app/workspace/runs/page.tsx");
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");

  assert.match(page, /VerifiedRunTimeline/);
  assert.match(index, /Run envelopes/);
  assert.match(index, /buildVerifiedTaskRun/);
  assert.match(component, /Why this is trustworthy/);
  assert.match(component, /Missing evidence/);
  assert.match(component, /Mutation firewall/);
  assert.match(component, /Agent flight recorder/);
  assert.match(component, /Trace-guided harness diagnosis/);
  assert.match(component, /diagnosis\.suggestedRepair/);
  assert.match(component, /Workflow plan/);
  assert.match(component, /Deterministic phases and specialist subagent steps/);
  assert.match(component, /Approve proposed mutation/);
  assert.match(component, /Reject proposed mutation/);
  assert.match(component, /data-testid=["']verified-run-timeline["']/);
  assert.match(shell, /\/workspace\/runs/);
});

test("browser harness marker script writes only the first-run proof marker contract", () => {
  const script = read("scripts/company-os-browser-harness-marker.mjs");

  assert.match(script, /company-os-first-run-smoke\.json/);
  assert.match(script, /first-run-title/);
  assert.match(script, /model-choice-ui-only/);
  assert.match(script, /latest-proof-output/);
  assert.match(script, /domSnapshot|snapshot/i);
  assert.match(script, /passed/);
  assert.match(script, /http:\/\/127\.0\.0\.1:3050\/workspace\/start/);
});

test("alpha eval pack covers five deterministic verified-run tasks", () => {
  const pack = read("config/verified-task-run-alpha-pack.json");
  const script = read("scripts/verified-task-run-alpha-pack-smoke.mjs");
  const parsed = JSON.parse(pack);

  assert.equal(parsed.schema, "company-os.verified-task-run-alpha-pack.v1");
  assert.equal(parsed.tasks.length, 5);
  [
    "docs_edit",
    "repo_diagnosis",
    "browser_first_run_proof",
    "failed_command_recovery",
    "proposed_mutation_requires_approval",
  ].forEach((id) => {
    assert.ok(parsed.tasks.some((task) => task.id === id), `missing task ${id}`);
    assert.match(script, new RegExp(id), `smoke script missing ${id}`);
  });
  assert.match(script, /runs\/verified-task-run-alpha-pack\.json/);
});
