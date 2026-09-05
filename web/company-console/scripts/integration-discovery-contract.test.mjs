import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..", "..", "..");

function read(path) {
  return readFileSync(resolve(ROOT, path), "utf8");
}

test("integrations.sh-style discovery is exposed as a Company OS contract", () => {
  const lib = read("web/company-console/app/lib/integration-discovery.ts");
  const route = read("web/company-console/app/api/integrations-discovery/route.ts");
  const doc = read("docs/company-os/INTEGRATIONS_DISCOVERY.md");
  const tools = read("src/tools/company_os_tools.rs");
  const mod = read("src/tools/mod.rs");
  const _registry = read("src/tools/registry.rs");

  assert.match(lib, /hsm\.company_os\.integration_discovery\.v1/, "library must emit the discovery schema");
  assert.match(route, /integration_discovery_response\.v1/, "route must emit response schema");
  assert.match(route, /MAX_REQUEST_BYTES/, "route must cap request size");
  assert.match(route, /invalid JSON body/, "route must handle malformed JSON");
  assert.match(route, /GET\(req: NextRequest\)/, "route must support GET discovery");
  assert.match(route, /POST\(req: NextRequest\)/, "route must support POST discovery");

  ["http", "openapi", "graphql", "mcp", "cli", "webhook", "rss", "browser"].forEach((surface) => {
    assert.match(lib, new RegExp(`"${surface}"`), `library missing surface ${surface}`);
  });

  ["github", "slack", "notion", "stripe", "linear", "google_workspace", "openai", "openrouter", "firecrawl", "searxng", "baselayer"].forEach((provider) => {
    assert.match(lib, new RegExp(`key: "${provider}"`), `seed catalog missing ${provider}`);
  });

  [
    "toolBlueprints",
    "COMPANY_OS_EXECUTOR_REQUEST_SCHEMA",
    "integration_executor_request.v1",
    "modelAgnostic",
    "credentialMode",
    "executorAdapter",
    "Bind the Executor contract",
    "routeThroughToolRegistry",
    "routeThroughReputation",
    "requireApprovalForMutations",
    "sandboxNetwork",
    "allowedHosts",
    "installPlan",
    "receipts",
    "connector_accounts",
    "company_tool_catalog",
    "external adapters",
    "executor",
  ].forEach((needle) => {
    assert.match(`${lib}\n${doc}`, new RegExp(needle), `missing Company OS integration field ${needle}`);
  });

  [
    "What To Copy From integrations.sh",
    "Company OS Coding Contract",
    "source facts",
    "normalizer / resolver",
    "typed Company OS document",
    "API envelope",
    "Workspace UI",
    "AgentChat tool",
    "proof receipt",
    "contract test",
    "Definition of done",
  ].forEach((needle) => {
    assert.match(doc, new RegExp(needle), `missing integrations.sh clarity contract term ${needle}`);
  });

  assert.match(tools, /TOOL_INTEGRATION_DISCOVER/, "Rust tool constant missing");
  assert.match(tools, /CompanyIntegrationDiscoverTool/, "Rust tool struct missing");
  assert.match(tools, /\/api\/integrations-discovery/, "Rust tool must call the integration discovery route");
  assert.match(tools, /company_integration_discover/, "Rust tool name missing");
  assert.match(mod, /CompanyIntegrationDiscoverTool/, "main tool module must export/register integration discovery");
  assert.match(mod, /company_integration_discover[\s\S]*network_request/, "ToolRegistry must classify integration discovery through canonical annotations");
});

test("integration import (executor lane) and the Workspace UI caller are wired", () => {
  const importLib = read("web/company-console/app/lib/integration-import.ts");
  const importRoute = read("web/company-console/app/api/integrations-discovery/import/route.ts");
  const beadsCli = read("web/company-console/app/lib/beads-cli.ts");
  const panel = read("web/company-console/app/components/workspace/CompanyIntegrationDiscoveryPanel.tsx");
  const credentialsPage = read("web/company-console/app/workspace/credentials/page.tsx");
  const tools = read("src/tools/company_os_tools.rs");
  const mod = read("src/tools/mod.rs");
  const registry = read("src/tools/registry.rs");

  assert.match(importLib, /hsm\.company_os\.integration_import\.v1/, "import lib must emit the import schema");
  assert.match(importLib, /needs_credentials/, "connector draft must be secret-free needs_credentials");
  assert.match(importLib, /executorRequestSchema/, "import plan must preserve the Executor contract");
  assert.match(importLib, /modelAgnostic: true/, "import plan must remain model agnostic");
  assert.match(importLib, /buildHealthCheckBeadArgs/, "import lib must build the br create argv");
  assert.match(importRoute, /reviewed=true is required/, "import route must gate on reviewed=true");
  assert.match(importRoute, /secrets are not accepted/, "import route must reject secret-bearing fields");
  assert.match(importRoute, /connector-accounts/, "import route must target the connector-accounts API");
  assert.match(importRoute, /companyOsServerFetch/, "connector writes must carry server-only Company OS authentication");
  assert.match(importRoute, /withCompanyOsPrincipal/, "connector writes must inherit the validated principal session");
  assert.match(importRoute, /result\.ok\s*\?\s*200\s*:\s*502/, "failed imports must not report HTTP 200");
  assert.match(beadsCli, /runBrJson/, "shared br CLI runner missing");

  assert.match(panel, /\/api\/integrations-discovery/, "workspace panel must call the discovery route");
  assert.match(panel, /\/api\/integrations-discovery\/import/, "workspace panel must call the import route");
  assert.match(panel, /aria-live/, "workspace panel must announce async results");
  assert.match(credentialsPage, /CompanyIntegrationDiscoveryPanel/, "Connectors page must mount the discovery panel");

  assert.match(tools, /company_integration_import/, "Rust import tool name missing");
  assert.match(tools, /company_beads_insight/, "Rust beads insight tool name missing");
  assert.match(mod, /CompanyIntegrationImportTool/, "main tool module must register integration import");
  assert.match(mod, /CompanyBeadsInsightTool/, "main tool module must register beads insight");
  assert.match(registry, /company_integration_import/, "ToolRegistry must classify integration import as mutating");
  assert.match(registry, /company_beads_insight/, "ToolRegistry must classify beads insight as read-only");
});
