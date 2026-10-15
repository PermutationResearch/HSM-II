import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { withGovernedMcpCall } from "./governed-mcp-call.js";
import { COMPANY_OS_MCP_TOOL_RISK } from "./tool-definitions.js";
import { writeRunGrantFile } from "./run-grant-file.js";

const companyId = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const runId = "e32d7547-027f-47a4-8560-e3c6c3eb2615";

test("Papercut capture fits the signed run ceiling without lowering remediation risk", async (t) => {
  const saved = { ...process.env };
  t.after(() => { process.env = saved; });
  Object.assign(process.env, {
    HSM_COMPANY_OS_MCP_RUN_GRANT: "test-payload",
    HSM_COMPANY_OS_MCP_RUN_GRANT_SIGNATURE: "test-signature",
    COMPANY_OS_BROKER_RUN_ID: runId, HSM_COMPANY_ID: companyId,
  });
  delete process.env.HSM_COMPANY_OS_RUN_GRANT_FILE;
  const risks: number[] = [];
  t.mock.method(globalThis, "fetch", async (input: URL | string, init: RequestInit = {}) => {
    if (new URL(String(input)).pathname.endsWith("/authorize")) {
      const body = JSON.parse(String(init.body));
      risks.push(body.risk_score);
      return Response.json({ decision: "allow", binding_digest: "sha256:" + "a".repeat(64) });
    }
    return Response.json({ settled: true });
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://127.0.0.1:3847", defaultCompanyId: companyId });
  for (const tool of ["company_os_papercut", "company_os_resolve_papercut", "company_os_promote_papercut"]) {
    await withGovernedMcpCall(client, tool, {}, "governed", async () => "ok", COMPANY_OS_MCP_TOOL_RISK[tool]);
  }
  assert.deepEqual(risks, [0.6, 0.7, 0.7]);
});

test("a governed MCP call presents the renewed grant once the session renews it", async (t) => {
  const grantFile = join(mkdtempSync(join(tmpdir(), "governed-mcp-grant-")), "grants", `${runId}.json`);
  await writeRunGrantFile(grantFile, {
    company_id: companyId, run_id: runId, payload: "renewed-payload", signature: "renewed-signature",
  });
  const saved = { ...process.env };
  t.after(() => {
    process.env = saved;
  });
  Object.assign(process.env, {
    HSM_COMPANY_OS_MCP_RUN_GRANT: "admission-payload",
    HSM_COMPANY_OS_MCP_RUN_GRANT_SIGNATURE: "admission-signature",
    COMPANY_OS_BROKER_RUN_ID: runId,
    HSM_COMPANY_ID: companyId,
    HSM_COMPANY_OS_RUN_GRANT_FILE: grantFile,
  });

  const seen: Array<{ path: string; grant: string | null; body: Record<string, unknown> }> = [];
  t.mock.method(globalThis, "fetch", async (input: URL | string, init: RequestInit = {}) => {
    const headers = new Headers(init.headers);
    const body = JSON.parse(String(init.body)) as Record<string, unknown>;
    const path = new URL(String(input)).pathname;
    seen.push({ path, grant: headers.get("x-hsm-run-capability-grant"), body });
    const value = path.endsWith("/authorize")
      ? { decision: "allow", binding_digest: "sha256:" + "a".repeat(64) }
      : { settled: true };
    return new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
  });

  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    bearerToken: "test-host-transport",
    defaultCompanyId: companyId,
  });
  const result = await withGovernedMcpCall(client, "company_os_dashboard", {}, "read_only", async () => "ok");

  assert.equal(result, "ok");
  assert.equal(seen.length, 2, "authorize and settle");
  for (const request of seen) {
    assert.equal(request.grant, "renewed-payload");
    assert.equal(request.body.grant_payload, "renewed-payload");
    assert.equal(request.body.grant_signature, "renewed-signature");
  }
});

test("a governed MCP call declares the tool's risk, defaulting to 0.7", async (t) => {
  const saved = { ...process.env };
  t.after(() => {
    process.env = saved;
  });
  Object.assign(process.env, {
    HSM_COMPANY_OS_MCP_RUN_GRANT: "admission-payload",
    HSM_COMPANY_OS_MCP_RUN_GRANT_SIGNATURE: "admission-signature",
    COMPANY_OS_BROKER_RUN_ID: runId,
    HSM_COMPANY_ID: companyId,
  });
  delete process.env.HSM_COMPANY_OS_RUN_GRANT_FILE;
  const risks: unknown[] = [];
  t.mock.method(globalThis, "fetch", async (input: URL | string, init: RequestInit = {}) => {
    const body = JSON.parse(String(init.body)) as Record<string, unknown>;
    const path = new URL(String(input)).pathname;
    if (path.endsWith("/authorize")) risks.push(body.risk_score);
    const value = path.endsWith("/authorize")
      ? { decision: "allow", binding_digest: "sha256:" + "b".repeat(64) }
      : { settled: true };
    return new Response(JSON.stringify(value), { status: 200, headers: { "content-type": "application/json" } });
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://127.0.0.1:3847",
    bearerToken: "test-host-transport",
    defaultCompanyId: companyId,
  });

  await withGovernedMcpCall(client, "company_os_world_propose", {}, "governed", async () => "ok", 0.5);
  await withGovernedMcpCall(client, "company_os_create_task", {}, "governed", async () => "ok");
  await withGovernedMcpCall(client, "company_os_world_inspect", {}, "read_only", async () => "ok", 0.5);

  assert.deepEqual(risks, [0.5, 0.7, 0], "declared, default governed, and read-only risks");
});
