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

test("verified run route renders one server-authoritative run story", () => {
  const page = read("web/company-console/app/workspace/runs/[runId]/page.tsx");
  const index = read("web/company-console/app/workspace/runs/page.tsx");
  const explorer = read("web/company-console/app/components/workspace/VerifiedRunExplorer.tsx");
  const component = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");
  const client = read("web/company-console/app/lib/run-story.ts");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");

  assert.match(page, /VerifiedRunTimeline/);
  assert.match(index, /Run envelopes/);
  assert.match(index, /import \{ VerifiedRunExplorer \} from ["']@\/app\/components\/workspace\/VerifiedRunExplorer["']/);
  assert.match(index, /<VerifiedRunExplorer runs=\{runs\} companySlug=\{companySlug\}/);
  assert.match(explorer, /buildVerifiedTaskRun\(run, \[\]\)/);
  assert.match(client, /hsm\.company_os\.run_story\.v1/);
  assert.match(component, /RunStoryNodeTree/);
  assert.match(component, /RunStoryEvidenceRail/);
  assert.match(component, /RunStoryInspector/);
  assert.match(component, /RunStoryActionBar/);
  assert.match(component, /RunStoryRawEvidence/);
  assert.match(component, /story\.run\.terminal/);
  assert.doesNotMatch(component, /buildVerifiedTaskRun|mutation_proposals|verified_run_status/);
  assert.match(component, /data-testid=["']verified-run-timeline["']/);
  assert.match(shell, /\/workspace\/runs/);
});

test("browser harness marker script writes only the first-run proof marker contract", () => {
  const script = read("scripts/company-os-browser-harness-marker.mjs");

  assert.match(script, /company-os-first-run-smoke\.json/);
  assert.match(script, /first-run-title/);
  assert.match(script, /model-choice-openrouter/);
  assert.match(script, /model-choice-ollama/);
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
