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
  const registry = read("src/tools/registry.rs");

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
  ].forEach((needle) => {
    assert.match(`${lib}\n${doc}`, new RegExp(needle), `missing Company OS integration field ${needle}`);
  });

  assert.match(tools, /TOOL_INTEGRATION_DISCOVER/, "Rust tool constant missing");
  assert.match(tools, /CompanyIntegrationDiscoverTool/, "Rust tool struct missing");
  assert.match(tools, /\/api\/integrations-discovery/, "Rust tool must call the integration discovery route");
  assert.match(tools, /company_integration_discover/, "Rust tool name missing");
  assert.match(mod, /CompanyIntegrationDiscoverTool/, "main tool module must export/register integration discovery");
  assert.match(registry, /company_integration_discover/, "ToolRegistry must classify integration discovery");
});
