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
