import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { buildReleaseManifest, RELEASE_MANIFEST_SCHEMA } from "./company-os-release-digest.mjs";

const ROOT = resolve(new URL("..", import.meta.url).pathname);

function readJson(path) {
  return JSON.parse(readFileSync(resolve(ROOT, path), "utf8"));
}

test("release manifest captures all independently versioned product inputs", () => {
  const manifest = buildReleaseManifest({ rootDir: ROOT, allowDirty: true, readinessReportId: "contract-test" });

  assert.equal(manifest.schema, RELEASE_MANIFEST_SCHEMA);
  assert.equal(manifest.release, "company-os-v1");
  assert.match(manifest.source.root.commit, /^[0-9a-f]{40}$/);
  assert.match(manifest.source.desktop.commit, /^[0-9a-f]{40}$/);
  assert.match(manifest.source.sdk.commit, /^[0-9a-f]{40}$/);
  assert.match(manifest.source.tree_digest, /^sha256:[0-9a-f]{64}$/);
  assert.match(manifest.contracts.mcp_lock.sha256, /^sha256:[0-9a-f]{64}$/);
  assert.match(manifest.contracts.cargo_locks.root.sha256, /^sha256:[0-9a-f]{64}$/);
  assert.match(manifest.contracts.cargo_locks.desktop.sha256, /^sha256:[0-9a-f]{64}$/);
  assert.match(manifest.contracts.provider_config.sha256, /^sha256:[0-9a-f]{64}$/);
  assert.equal(manifest.contracts.provider_config.provider, "openrouter");
  assert.equal(manifest.contracts.provider_config.model, "openai/gpt-oss-120b:free");
  assert.match(manifest.contracts.runtime_policy.sha256, /^sha256:[0-9a-f]{64}$/);
  assert.match(manifest.contracts.velora_pack.sha256, /^sha256:[0-9a-f]{64}$/);
  assert.match(manifest.contracts.migration_head.filename, /^\d+__.+\.sql$/);
  assert.ok(manifest.manifest_digest.startsWith("sha256:"));
});

test("canonical authority matrix classifies every cross-cutting concern", () => {
  const matrix = readJson("config/company-os-canonical-authority-matrix.v1.json");
  const expectedConcerns = ["authn", "authz", "tenant", "admission", "approval", "credentials", "network", "runtime", "receipt", "recovery"];

  assert.equal(matrix.schema, "hsm.company_os.canonical_authority_matrix.v1");
  assert.deepEqual(matrix.contract_classes, ["authoritative", "generated", "adapter"]);
  assert.deepEqual(matrix.rows.map((row) => row.concern), expectedConcerns);
  for (const row of matrix.rows) {
    assert.ok(row.id);
    assert.ok(row.authority);
    assert.ok(existsSync(resolve(ROOT, row.authority)), `${row.id} authority exists`);
    assert.equal(row.contract_class, "authoritative");
    for (const adapter of row.adapters) assert.ok(existsSync(resolve(ROOT, adapter)), `${row.id} adapter exists`);
  }
});

test("AgentChat routes enter through the shared turn runner and do not own credentials", () => {
  const replyRoute = readFileSync(resolve(ROOT, "web/company-console/app/api/agent-chat-reply/route.ts"), "utf8");
  const streamRoute = readFileSync(resolve(ROOT, "web/company-console/app/api/agent-chat-reply/stream/route.ts"), "utf8");
  const streamServer = readFileSync(resolve(ROOT, "web/company-console/app/lib/agent-chat-stream-server.ts"), "utf8");
  const turnEngine = readFileSync(resolve(ROOT, "web/company-console/app/lib/agent-chat-turn-engine.ts"), "utf8");

  assert.match(replyRoute, /runAgentChatTurn/);
  assert.match(streamRoute, /runAgentChatTurn/);
  assert.match(turnEngine, /executeAgentChatTurnImplementation/);
  assert.match(streamServer, /companyOsServerFetch/);
  assert.doesNotMatch(streamServer, /(?:OPENROUTER_API_KEY|ANTHROPIC_API_KEY|HSM_[A-Z0-9_]*API_KEY)/);
  assert.doesNotMatch(streamServer, /from ["']node:(?:child_process|fs|net|tls)["']/);
});
