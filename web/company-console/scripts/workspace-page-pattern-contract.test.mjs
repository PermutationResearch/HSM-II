import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("shared workspace page pattern encodes state, requirements, evidence, recovery, and one action", () => {
  const component = read("app/components/workspace/WorkspacePagePattern.tsx");
  const contract = read("app/lib/workspace-page-contract.ts");

  assert.match(contract, /WorkspaceRouteState/);
  assert.match(contract, /primaryAction/);
  assert.match(contract, /requirements/);
  assert.match(contract, /evidence/);
  assert.match(contract, /recovery/);
  assert.match(contract, /ready|needs_input|blocked|degraded/);

  assert.match(component, /aria-labelledby=\{headingId\}/);
  assert.match(component, /Primary action/);
  assert.match(component, /Current state/);
  assert.match(component, /Requirements/);
  assert.match(component, /Evidence/);
  assert.match(component, /Recovery/);
});

test("high-traffic workspace routes use the shared page pattern", () => {
  const runs = read("app/workspace/runs/page.tsx");
  const search = read("app/components/workspace/CompanySearchSurface.tsx");
  const routines = read("app/components/workspace/RoutineEnginePanel.tsx");
  const businessData = read("app/workspace/business-data/page.tsx");

  for (const source of [runs, search, routines, businessData]) {
    assert.match(source, /WorkspacePagePattern/);
    assert.match(source, /routeState/);
  }

  assert.match(runs, /Open latest run|Start a task/);
  assert.match(search, /Focus search/);
  assert.match(routines, /Record run request/);
  assert.match(businessData, /Business Data/);
  assert.match(businessData, /Canonical entities/);
  assert.match(businessData, /Live sync lanes/);
  assert.match(businessData, /Data quality/);
  assert.match(businessData, /Business definitions/);
  assert.match(businessData, /Analytics lane/);
  assert.match(businessData, /\/intelligence\/business-data\/quality\/run/);
  assert.match(businessData, /\/intelligence\/business-data\/analytics\/run/);
});

test("workspace hire isolates search parameters behind a Suspense boundary", () => {
  const hire = read("app/workspace/hire/page.tsx");

  assert.match(hire, /import \{[^}]*Suspense[^}]*\} from ["']react["']/);
  assert.match(hire, /function WorkspaceHireContent\(\)/);
  assert.match(hire, /<Suspense[\s\S]*<WorkspaceHireContent \/>[\s\S]*<\/Suspense>/);
});

test("business data layer is reachable from workspace and scenario proof", () => {
  const shell = read("app/components/console/ConsoleAppShell.tsx");
  const scenarioLab = read("../../src/company_os/scenario_lab.rs");
  const businessData = read("../../src/company_os/business_data.rs");
  const httpApi = read("../../src/company_os/http_api.rs");
  const httpApiFamilies = read("../../src/company_os/http_api/families.rs");

  assert.match(shell, /\/workspace\/business-data/);
  assert.match(shell, /Business Data/);
  assert.match(httpApi, /families::radar_routes\(\)/);
  assert.match(httpApiFamilies, /\.merge\(os::business_data::router\(\)\)/);
  assert.match(businessData, /company_customers/);
  assert.match(businessData, /company_products/);
  assert.match(businessData, /company_orders/);
  assert.match(businessData, /company_tickets/);
  assert.match(businessData, /company_invoices/);
  assert.match(businessData, /scenario_data_snapshot/);
  assert.match(scenarioLab, /scenario_data_snapshot/);
  assert.match(scenarioLab, /canonical_business_data_unavailable/);
});

test("Scenario Lab is registered as a schema-routed AgentChat tool", () => {
  const agentChat = read("app/lib/agent-chat-server.ts");
  const turnImplementation = read("app/lib/agent-chat-stream-server.ts");
  const rustTools = read("../../src/tools/company_os_tools.rs");
  const rustMod = read("../../src/tools/mod.rs");

  assert.match(agentChat, /COMPANY_SCENARIO_RUN_TOOL_SCHEMA/);
  assert.match(agentChat, /planScenarioToolCall/);
  assert.match(agentChat, /executeScenarioToolCall/);
  assert.match(turnImplementation, /tool_call_route:\s*scenarioToolCall\.route/);
  assert.match(turnImplementation, /tool_name:\s*"company_scenario_run"/);
  assert.match(turnImplementation, /deterministic_command_lane/);
  assert.match(turnImplementation, /reputation_gate/);
  assert.match(rustTools, /TOOL_SCENARIO_RUN:\s*&str\s*=\s*"company_scenario_run"/);
  assert.match(rustTools, /pub struct CompanyScenarioRunTool/);
  assert.match(rustTools, /company_scenario_run completed/);
  assert.match(rustMod, /CompanyScenarioRunTool::new\(\)/);
});

test("workspace page pattern has minimalist CSS hooks and accessible focus semantics", () => {
  const css = read("app/globals.css");

  assert.match(css, /\.pc-page-pattern/);
  assert.match(css, /\.pc-page-pattern__summary/);
  assert.match(css, /\.pc-page-pattern__section/);
  assert.match(css, /focus-visible/);
});
