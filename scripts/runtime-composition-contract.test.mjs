import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (path) => readFileSync(join(root, path), "utf8");

test("composition dump is diagnostic-only and redacted", () => {
  const cli = read("src/bin/hsm_console.rs");
  const cliArgs = read("src/bin/hsm_console/hsm_console_cli.rs");
  const module = read("src/company_os/runtime_composition.rs");
  const docs = read("docs/company-os/RUNTIME_COMPOSITION_DUMP.md");
  assert.match(cliArgs, /dump-composition/);
  assert.match(cliArgs, /dump-profile/);
  assert.match(cliArgs, /profile-diff/);
  assert.match(cli, /runtime_composition::current/);
  // The source under test is Rust, so the profile-kind branch uses Rust's
  // equality operator rather than JavaScript's strict-equality spelling.
  assert.match(cli, /baseline_kind\s*==\s*"layered_profile"/);
  assert.match(cli, /runtime_composition::layered_current/);
  assert.match(module, /pub const SCHEMA/);
  assert.match(module, /agent_provider_paths/);
  assert.match(module, /tool_sources/);
  assert.match(module, /register_personal_mcp_manifest_tools/);
  assert.match(module, /register_personal_ops_tools/);
  assert.match(module, /register_skill_md_tools/);
  assert.match(module, /OllamaClient/);
  assert.match(module, /runtime_composition_digest/);
  assert.match(module, /looks_secret_key/);
  assert.match(module, /authorization=/);
  assert.match(module, /deployment_profile/);
  assert.match(module, /"effective"/);
  assert.match(module, /validate_redacted_composition/);
  assert.match(docs, /Reachability is not claimed/);
  assert.match(docs, /dump-profile/);
});

test("canonical admissions attach server-owned composition evidence", () => {
  for (const path of [
    "src/company_os/agent_runs.rs",
    "src/company_os/http_worker.rs",
    "src/company_os/execution_controller.rs",
    "src/company_os/http_api/auto_dispatch.rs",
    "src/company_os/external_adapter.rs",
  ]) {
    const source = read(path);
    assert.match(source, /runtime_composition/,
      `${path} should bind composition evidence at admission`);
  }
});

test("admitted Company OS agent turns install governed spill before execution", () => {
  for (const path of [
    "src/company_os/http_worker.rs",
    "src/company_os/http_ops.rs",
  ]) {
    const source = read(path);
    assert.match(
      source,
      /install_governed_spill_store/,
      `${path} should install the tenant/run-bound spill store on admitted runs`,
    );
  }

  // AgentChat wires the same governed implementation directly to its
  // ProviderTurnExecutor, so it does not call the shared registry helper.
  const agentChat = read("src/company_os/http_companies.rs");
  const store = agentChat.indexOf("CompanyOsSpillStore::new(");
  const attach = agentChat.indexOf(".spill_store(", store);
  const execute = agentChat.indexOf(".run_turn_with_cancel(", attach);
  assert.ok(store >= 0, "AgentChat should construct the canonical governed spill store");
  assert.ok(attach > store, "AgentChat should attach the store to its provider executor");
  assert.ok(execute > attach, "AgentChat should attach governed spill before running the turn");
  assert.match(
    agentChat.slice(store, attach),
    /company_id,\s*run_id,\s*None,\s*None,\s*actor\.clone\(\),\s*turn_context\.governance\.clone\(\)/,
    "the direct AgentChat store must carry the admitted tenant, run, actor, and governance context",
  );
});

test("the source audit classifies every agent_runs creation seam", () => {
  const audit = read("scripts/company-os-run-admission-audit.mjs");
  assert.match(audit, /production_admission/);
  assert.match(audit, /backfill/);
  assert.match(audit, /fixture/);
  assert.match(audit, /composition_evidence/);
});

test("artifact readback remains tenant-authorized and integrity-checked", () => {
  const artifacts = read("src/company_os/blob_artifacts.rs");
  const storage = read("src/object_storage.rs");
  const adapter = read("src/company_os/agent_transport_adapter.rs");
  assert.match(artifacts, /require_governed_principal_read_only_tx/);
  assert.match(artifacts, /begin_read_only_tenant_transaction/);
  assert.match(artifacts, /content_digest/);
  assert.match(artifacts, /Sha256::digest/);
  assert.match(artifacts, /company_retention_cutoff/);
  assert.match(storage, /head_object/);
  assert.match(storage, /get_object_range/);
  assert.doesNotMatch(storage, /\.get_object\(key\)/,
    "artifact reads must not issue an unrestricted S3 GET");
  assert.match(adapter, /commit governed spill transaction is ambiguous/);
  assert.match(adapter, /object retained for reconciliation/);
});
