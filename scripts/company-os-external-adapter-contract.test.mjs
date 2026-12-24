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
  const families = read("src/company_os/http_api/families.rs");
  const adapter = read("src/company_os/external_adapter.rs");
  const module = read("src/company_os/mod.rs");
  const manifest = JSON.parse(read("docs-site/sync-manifest.json"));

  assert.match(module, /external_adapter/);
  assert.match(api, /external_adapter_routes\(\)/);
  assert.match(families, /external_adapter::router\(\)/);
  assert.match(adapter, /external-adapter\/contract/);
  assert.match(adapter, /external-adapter\/diagnose/);
  assert.ok(
    manifest.entries.some(
      (entry) =>
        entry.repoPath === "docs/company-os/EXTERNAL_ADAPTER_LANE.md" &&
        entry.slug === "external-adapter-lane",
    ),
    "docs-site manifest must sync the external adapter lane doc",
  );
});

test("Company OS runtime dispatches external adapter runs with receipts", () => {
  const doc = read("docs/company-os/EXTERNAL_ADAPTER_LANE.md");
  const externalAdapter = read("src/company_os/external_adapter.rs");
  const worker = read("src/company_os/http_worker.rs");
  const externalDispatch = read("src/company_os/http_worker/external_dispatch.rs");

  [
    "/api/company/companies/:company_id/external-adapter/wake",
    "/api/company/companies/:company_id/agent-runs/:run_id/external-adapter/claim",
    "/api/company/companies/:company_id/agent-runs/:run_id/external-adapter/progress",
    "/api/company/companies/:company_id/agent-runs/:run_id/external-adapter/complete",
    "/api/company/companies/:company_id/external-adapter/reconcile",
  ].forEach((route) => assert.match(externalAdapter, new RegExp(route.replaceAll("/", "\\/"))));

  [
    "external_adapter_wake_created",
    "external_adapter_wake_sent",
    "external_adapter_wake_failed",
    "external_adapter_runner_claimed",
    "external_adapter_runner_progress",
    "external_adapter_runner_completed",
    "external_adapter_claim_timeout",
    "external_adapter_idle_timeout",
    "external_adapter_max_lifetime_timeout",
  ].forEach((eventType) => assert.match(externalAdapter, new RegExp(eventType)));

  assert.match(externalAdapter, /pub async fn dispatch_external_wake/);
  assert.match(externalAdapter, /pub async fn reconcile_bridged_runs/);
  assert.match(externalAdapter, /external_system,\s*status,\s*summary,\s*meta/);
  assert.match(externalAdapter, /server_runs_model": false/);
  assert.match(externalAdapter, /emits_usage_or_cost": false/);
  assert.match(externalAdapter, /"cost_usd": Value::Null/);
  assert.match(worker, /resolve_run_profile_for_task/);
  assert.match(externalDispatch, /adapter_type[\s\S]*eq_ignore_ascii_case\("external"\)/);
  assert.match(externalDispatch, /execution_mode": "external_adapter"/);
  assert.match(doc, /Runtime Wake API/);
  assert.match(doc, /Runner Relay API/);
  assert.match(doc, /Bridged Recovery API/);
  assert.doesNotMatch(doc, /Next implementation slice: make the worker dispatcher honor/);
});

test("Company OS web search runs through one gateway with SearXNG as a provider", () => {
  const doc = read("docs/company-os/EXTERNAL_ADAPTER_LANE.md");
  const env = read(".env.example");
  const module = read("src/company_os/mod.rs");
  const searxng = read("src/company_os/searxng.rs");
  const providers = read("src/tools/web_search.rs");
  const gateway = read("src/company_os/web_search_gateway.rs");
  const tools = read("src/tools/company_os_tools.rs");
  const extract = read("src/tools/company_web_extract.rs");
  const registry = read("src/tools/mod.rs");

  assert.match(doc, /Web Search Gateway/);
  assert.match(doc, /web_search_evidence:<id>/);
  assert.match(doc, /curl -sS/);
  assert.match(doc, /import requests/);
  assert.match(env, /SEARXNG_URL=http:\/\/127\.0\.0\.1:8888/);
  assert.match(env, /HSM_WEB_SEARCH_PROVIDERS=/);
  assert.match(module, /pub mod searxng/);
  assert.match(module, /pub mod web_search_gateway/);

  assert.match(searxng, /format"\s*,\s*"json"/);
  assert.match(searxng, /pageno/);
  assert.match(searxng, /MAX_SEARXNG_BODY_BYTES/);

  assert.match(providers, /pub struct ProviderChain/);
  assert.match(
    providers,
    /ProviderKind::Searxng,\s*ProviderKind::Brave,\s*ProviderKind::Serper,\s*ProviderKind::DuckDuckGo/,
  );
  assert.match(gateway, /"\/api\/company\/companies\/:company_id\/web-search"/);
  assert.match(gateway, /record_governed_receipt_returning_id_tx/);

  assert.match(tools, /const TOOL_WEB_SEARCH:\s*&str\s*=\s*"company_web_search"/);
  assert.match(tools, /\/api\/company\/companies\/\{company_id\}\/web-search/);
  assert.doesNotMatch(tools, /fell back to web_search/);
  assert.match(tools, /CompanyToolsBatchTool[\s\S]*CompanyWebSearchTool::new/);
  assert.match(tools, /CompanyToolsBatchTool[\s\S]*CompanyWebExtractTool::new/);
  assert.match(extract, /company_web_extract/);
  assert.match(extract, /FirecrawlScrapeTool/);
  assert.match(extract, /direct HTTP extract/);
  assert.match(extract, /MAX_EXTRACT_URLS:\s*usize\s*=\s*5/);
  assert.match(registry, /CompanyWebSearchTool/);
  assert.match(registry, /CompanyWebExtractTool/);
  assert.match(registry, /registry\.register\(Arc::new\(CompanyWebSearchTool::new\(\)\)\)/);
  assert.match(registry, /registry\.register\(Arc::new\(CompanyWebExtractTool::new\(\)\)\)/);
});
