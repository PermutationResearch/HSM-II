import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

test("Company OS authored work package tools are registered and documented", () => {
  const toolsMod = read("src/tools/mod.rs");
  const batch = read("src/tools/company_os_tools.rs");
  const _registry = read("src/tools/registry.rs");
  const api = read("src/company_os/work_package_api.rs");
  const router = read("src/company_os/http_api.rs");
  const docs = read("docs/company-os/AUTHORED_WORK_PACKAGES.md");

  [
    "CompanyDaemonValidateTool",
    "CompanyDaemonInstallTool",
    "CompanyDaemonWakeTool",
    "CompanyWorkflowCompileTool",
    "CompanyWorkflowDoctorTool",
    "CompanyWorkflowTriggerTool",
    "CompanyHaloTraceReportTool",
    "CompanyContextCanvasBranchTool",
  ].forEach((name) => {
    assert.match(toolsMod, new RegExp(name), `tools mod missing ${name}`);
    assert.match(batch, new RegExp(name), `company_tools_batch missing ${name}`);
  });

  [
    "company_daemon_validate",
    "company_daemon_install",
    "company_daemon_wake",
    "company_workflow_compile",
    "company_workflow_doctor",
    "company_workflow_trigger",
    "company_halo_trace_report",
    "company_context_canvas_branch",
  ].forEach((name) => {
    assert.match(toolsMod, new RegExp(name), `canonical tool policy missing ${name}`);
    assert.match(docs, new RegExp(name), `docs missing ${name}`);
  });

  [
    "/work-packages/daemon/install",
    "/work-packages/daemon/wake",
    "/work-packages/workflow/trigger",
    "/context-canvas/branches",
  ].forEach((route) => {
    assert.match(api, new RegExp(route.replaceAll("/", "\\/")), `work package API missing ${route}`);
  });
  assert.match(router, /work_package_api::router\(\)/, "Company OS router must mount work-package API routes");
});

test("DaemonPack and workflow sample files use reviewable contracts", () => {
  const daemon = read(".agents/daemons/company-os-docs-drift/DAEMON.md");
  const registry = read("company-workflows/registry.yml");
  const entry = read("company-workflows/workflows/customer-feedback-proof/entry.md");
  const review = read("company-workflows/workflows/customer-feedback-proof/review.md");

  ["id:", "purpose:", "watch:", "schedule:", "routines:", "deny:", "limits:"].forEach((field) => {
    assert.match(daemon, new RegExp(`\\b${field.replace(":", "")}:`), `daemon missing ${field}`);
  });
  assert.match(registry, /events:\s*\n\s+CustomerTicket:/, "workflow registry missing CustomerTicket event");
  assert.match(registry, /agents:\s*\n\s+ResearchAnalyst:/, "workflow registry missing ResearchAnalyst agent");
  assert.match(entry, /\bon:\s*CustomerTicket/, "entry step must trigger on CustomerTicket");
  assert.match(entry, /\boutput:/, "entry step must declare typed output");
  assert.match(review, /\bafter:\s*\n\s+- entry/, "review step must depend on entry");
});

test("Workspace exposes DaemonPack and Context Canvas routes", () => {
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const daemonsPage = read("web/company-console/app/workspace/daemons/page.tsx");
  const canvasPage = read("web/company-console/app/workspace/context-canvas/page.tsx");

  assert.match(shell, /\/workspace\/daemons/, "sidebar missing daemons route");
  assert.match(shell, /\/workspace\/context-canvas/, "sidebar missing context canvas route");
  assert.match(daemonsPage, /data-testid="workspace-daemons"/, "daemons page missing stable test id");
  assert.match(daemonsPage, /company_workflow_trigger/, "daemons page missing workflow trigger command");
  assert.match(daemonsPage, /Install daemon/, "daemons page missing install action");
  assert.match(daemonsPage, /Wake into Bead/, "daemons page missing wake action");
  assert.match(daemonsPage, /Trigger sample workflow/, "daemons page missing workflow trigger action");
  assert.match(canvasPage, /data-testid="workspace-context-canvas"/, "context canvas page missing stable test id");
  assert.match(canvasPage, /company_context_canvas_branch/, "context canvas page missing branch tool receipt");
  assert.match(canvasPage, /Save branch \+ Bead/, "context canvas page missing persistence action");
});
