import assert from "node:assert/strict";
import { generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const broker = fileURLToPath(new URL("./provider-broker-implementation", import.meta.url));
const tools = ["company_os_desktop_observe", "company_os_desktop_computer"];

function launch(mcpTools, nativeTools) {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const now = Math.floor(Date.now() / 1000);
  const claims = {
    schema: "hsm.company_os.run_capability_grant.v1", grant_id: randomUUID(),
    company_id: randomUUID(), principal: "desktop-test", role: "owner", run_id: randomUUID(),
    provider: "codex", model: "test-model", scopes: ["company_os:tasks"],
    mcp_tools: mcpTools, native_tools: nativeTools, workspace_roots: ["/private/tmp"],
    command_prefixes: [], egress_domains: ["127.0.0.1"], allow_subagents: false,
    risk_ceiling: 0.65, issued_at_unix: now, expires_at_unix: now + 300, delegable: false,
  };
  const payload = Buffer.from(JSON.stringify(claims));
  const signature = sign(null, Buffer.concat([Buffer.from(`${claims.schema}\0`), payload]), privateKey);
  return spawnSync("bash", [broker, "--mcp"], {
    encoding: "utf8", timeout: 10_000,
    env: {
      PATH: process.env.PATH, HOME: process.env.HOME,
      COMPANY_OS_BROKER_ENV_FILE: "/dev/null",
      COMPANY_OS_BROKER_PROVIDER: "codex",
      COMPANY_OS_BROKER_MCP_SURFACE: "desktop",
      // This must be refused before any protected credentials are resolved.
      HSM_COMPANY_DESKTOP_API_BASE: "https://untrusted.invalid",
      COMPANY_OS_BROKER_RUN_GRANT: payload.toString("base64url"),
      COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE: signature.toString("base64url"),
      HSM_RUN_CAPABILITY_VERIFYING_KEY: `base64:${publicKey.export({format:"der", type:"spki"}).subarray(-32).toString("base64")}`,
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_SCHEMA: "hsm.company_os.host_model_binding.v1",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_PROVIDER: "codex",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_MODEL: "test-model",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_EFFECTIVE_MODEL: "test-model",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_SOURCE: "zeron_selected",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_AUTHORITY: "zeron",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_REFERENCE: "desktop-test",
      COMPANY_OS_BROKER_HOST_MODEL_BINDING_FALLBACK_POLICY: "deny",
    },
  });
}

test("desktop broker requires both signed tools and native desktop authority", () => {
  for (const [mcp, native] of [[tools, []], [[tools[0]], ["desktop_control"]], [[tools[1]], ["desktop_control"]]]) {
    const result = launch(mcp, native);
    assert.equal(result.status, 78, result.stderr);
    assert.match(result.stderr, /grant signature is invalid or its claims are unusable/);
    assert.equal(result.stdout, "");
  }
});

test("valid desktop grant cannot redirect host credentials to a provider-chosen origin", () => {
  const result = launch(tools, ["desktop_control"]);
  assert.equal(result.status, 78, result.stderr);
  assert.match(result.stderr, /requires the managed local origin/);
  assert.equal(result.stdout, "");
});
