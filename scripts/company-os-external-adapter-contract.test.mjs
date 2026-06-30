import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(root, path), "utf8");
}

test("Company OS documents a native external adapter lane", () => {
  const doc = read("docs/company-os/EXTERNAL_ADAPTER_LANE.md");

  [
    "Company OS-native first",
    "No Paperclip drop-in claim",
    "noop",
    "webhook",
    "bridged",
    "supportsInstructionsBundle",
    "supportsLocalAgentJwt",
    "supportsSkills",
    "requiresMaterializedRuntimeSkills",
    "claimGraceMs",
    "bridgedTimeoutMs",
    "bridgedMaxMs",
    "config diagnostics",
  ].forEach((needle) => assert.match(doc, new RegExp(needle)));
});

test("Rust external adapter contract is cost-safe and bounded", () => {
  const source = read("src/company_os/external_adapter.rs");

  assert.match(source, /ExternalAdapterCapabilities/);
  assert.match(source, /server_runs_model:\s*false/);
  assert.match(source, /emits_usage_or_cost:\s*false/);
  assert.match(source, /cost_usd:\s*None/);
  assert.match(source, /ExternalAdapterMode::Noop/);
  assert.match(source, /ExternalAdapterMode::Webhook/);
  assert.match(source, /ExternalAdapterMode::Bridged/);
  assert.match(source, /DEFAULT_CLAIM_GRACE_MS:\s*u64\s*=\s*12_000/);
  assert.match(source, /DEFAULT_BRIDGED_IDLE_TIMEOUT_MS:\s*u64\s*=\s*600_000/);
  assert.match(source, /DEFAULT_BRIDGED_MAX_MS:\s*u64\s*=\s*3_600_000/);
});

test("HTTP API exposes external adapter contract and diagnostics", () => {
  const api = read("src/company_os/http_api.rs");
  const module = read("src/company_os/mod.rs");
  const manifest = JSON.parse(read("docs-site/sync-manifest.json"));

  assert.match(module, /external_adapter/);
  assert.match(api, /external_adapter::router\(\)/);
  assert.match(api, /external-adapter\/contract/);
  assert.match(api, /external-adapter\/diagnose/);
  assert.ok(
    manifest.entries.some(
      (entry) =>
        entry.repoPath === "docs/company-os/EXTERNAL_ADAPTER_LANE.md" &&
        entry.slug === "external-adapter-lane",
    ),
    "docs-site manifest must sync the external adapter lane doc",
  );
});

test("Company OS has SearXNG JSON search with bounded fallback behavior", () => {
  const doc = read("docs/company-os/EXTERNAL_ADAPTER_LANE.md");
  const env = read(".env.example");
  const module = read("src/company_os/mod.rs");
  const searxng = read("src/company_os/searxng.rs");
  const tools = read("src/tools/company_os_tools.rs");
  const registry = read("src/tools/mod.rs");

  assert.match(doc, /SearXNG Search Adapter/);
  assert.match(doc, /curl -sS/);
  assert.match(doc, /import requests/);
  assert.match(env, /SEARXNG_URL=http:\/\/127\.0\.0\.1:8888/);
  assert.match(module, /pub mod searxng/);

  assert.match(searxng, /format"\s*,\s*"json"/);
  assert.match(searxng, /categories/);
  assert.match(searxng, /pageno/);
  assert.match(searxng, /MAX_SEARXNG_PAGES:\s*u32\s*=\s*5/);
  assert.match(searxng, /MAX_SEARXNG_BODY_BYTES/);
  assert.match(searxng, /normalize_searxng_categories/);

  assert.match(tools, /const TOOL_WEB_SEARCH:\s*&str\s*=\s*"company_web_search"/);
  assert.match(tools, /SearXNG unavailable; fell back to web_search/);
  assert.match(tools, /SEARXNG_URL is not configured; used fallback web_search/);
  assert.match(tools, /CompanyToolsBatchTool[\s\S]*CompanyWebSearchTool::new/);
  assert.match(registry, /CompanyWebSearchTool/);
  assert.match(registry, /registry\.register\(Arc::new\(CompanyWebSearchTool::new\(\)\)\)/);
});
