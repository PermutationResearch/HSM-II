import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

async function source(relativePath) {
  return readFile(join(root, relativePath), "utf8");
}

test("Company OS router exposes every HSM native-spine contract", async () => {
  const modules = await source("src/company_os/mod.rs");
  // Route families are merged in http_api.rs and in http_api/families.rs.
  const router =
    (await source("src/company_os/http_api.rs")) +
    (await source("src/company_os/http_api/families.rs"));

  for (const moduleName of ["adapter_protocol", "company_skills", "gateway"]) {
    assert.match(modules, new RegExp(`pub mod ${moduleName};`));
    assert.match(router, new RegExp(`\\.merge\\((?:os::)?${moduleName}::router\\(\\)\\)`));
  }
});

test("adapter catalog is HSM-owned and describes all compatibility families", async () => {
  const adapters = await source("src/company_os/adapter_protocol.rs");

  assert.match(adapters, /hsm\.company_os\.adapter\.v1/);
  assert.match(adapters, /HSM_NATIVE_WORKER_ID: &str = "hsm_native_worker"/);
  assert.match(adapters, /HSM_NATIVE_WORKER_PERSISTED_TOKEN: &str = "native_hermes"/);
  for (const field of [
    "capabilities",
    "required_permissions",
    "execution_mode",
    "transcript",
    "artifacts",
    "receipts",
  ]) {
    assert.match(adapters, new RegExp(`pub ${field}:`));
  }
  for (const family of [
    "vendor_cli:codex",
    "vendor_cli:claude_code",
    "vendor_cli:opencode",
    "mcp",
    "browser",
  ]) {
    assert.ok(adapters.includes(`"${family}"`), `missing adapter ${family}`);
  }
});

test("company skills migration defines the canonical promotion contract", async () => {
  const skills = await source("src/company_os/company_skills.rs");
  const migration = await source("migrations/20260811020000__hsm_company_skill_contract.sql");

  for (const field of [
    "permissions",
    "required_tools",
    "expected_artifacts",
    "eval_fixtures",
    "governance_class",
    "promotion_evidence",
    "import_format",
  ]) {
    assert.ok(skills.includes(`pub ${field}:`), `missing skill field ${field}`);
    assert.match(migration, new RegExp(`\\b${field}\\b`));
  }
  assert.match(migration, /\bcontent_sha256\b/);
  assert.match(skills, /pub fn content_sha256\(/);
  assert.match(migration, /lifecycle <> 'promoted'/);
  assert.match(migration, /WHEN source ILIKE '%hermes%' THEN 'hermes_skill_md'/);
  assert.match(skills, /promoted skill requires promotion evidence/);
  assert.match(skills, /lifecycle='promoted' AS runtime_promoted/);
  assert.match(skills, /get\(list_company_skills\)\.put\(put_company_skill\)/);
});

test("memory search returns citation-ready hydrated evidence", async () => {
  const memory = await source("src/company_os/company_memory.rs");
  const tools = await source("src/tools/company_os_tools.rs");

  assert.match(memory, /citation_token: format!\("\[memory:\{\}\]", matched\.id\)/);
  for (const field of [
    "channel_scores",
    "matched_via",
    "supporting_chunks",
    "source_label",
    "lineage_summary",
  ]) {
    assert.match(memory, new RegExp(`pub ${field}:`));
  }
  assert.match(tools, /Cite the exact returned token for claims grounded in company memory/);
});

test("gateway ingress and egress are tenant-governed, durable, and receipt-backed", async () => {
  const gateway = await source("src/company_os/gateway.rs");
  const migration = await source("migrations/20260811030000__company_os_governed_gateway.sql");

  assert.match(gateway, /inbound_idempotency_key/);
  assert.match(gateway, /outbound_idempotency_key/);
  assert.match(gateway, /pg_advisory_xact_lock/);
  assert.match(gateway, /policy\.0\.get\("outbound_enabled"\)/);
  assert.match(gateway, /revalidate_mutation_admission_tx/);
  assert.match(gateway, /append_outbound_event_and_receipt/);
  assert.match(gateway, /GatewayOutboundStatus::Claimed[\s\S]*GatewayOutboundAction::Deliver/);
  assert.match(gateway, /\(Self::Claimed, GatewayOutboundAction::Fail\)/);
  assert.doesNotMatch(gateway, /GatewayOutboundStatus::Cancelled/);

  assert.match(migration, /company_gateway_events_append_only/);
  assert.match(migration, /FORCE ROW LEVEL SECURITY/);
  assert.match(migration, /UNIQUE \(company_id, idempotency_key\)/);
  assert.match(migration, /matching company_gateway_events row and governance receipt/);
});

test("native worker v2 requires prompt and finalization receipts and rechecks human gates", async () => {
  // The skill-prompt text lives in the http_worker/worker_skill_prompt.rs submodule.
  const worker =
    (await source("src/company_os/http_worker.rs")) +
    (await source("src/company_os/http_worker/worker_skill_prompt.rs"));

  assert.match(
    worker,
    /effective_prompt_receipt: Option<super::prompt_receipts::EffectivePromptReceipt>/,
  );
  assert.match(worker, /native_terminal_after_governance_recheck\(terminal, requires_human\)/);
  assert.match(worker, /missing_successful_finalize_response_receipt/);
  assert.match(worker, /event\.tool_name\.as_deref\(\) == Some\("finalize_response"\)/);
  assert.match(worker, /"tool_start"\s*\|\s*"tool_start_delta"/);
  assert.match(worker, /Standard: promoted HSM Company Skill/);
  assert.match(worker, /Compatibility input: lifecycle=/);
  assert.match(worker, /governance_class,[\s\S]*required_tools,expected_artifacts/);
});
