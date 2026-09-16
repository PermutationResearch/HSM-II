import assert from "node:assert/strict";
import test from "node:test";
import { CompanyOsDesktopClient } from "./client.js";
import { discoverDesktopMcpConfig } from "./host-bootstrap.js";
import { desktopResult } from "./mcp-server.js";

const company = "00000000-0000-4000-8000-000000000001";
const run = "00000000-0000-4000-8000-000000000002";
const adapter = "00000000-0000-4000-8000-000000000003";
const frame = "00000000-0000-4000-8000-000000000004";
const env = {
  HSM_COMPANY_DESKTOP_API_BASE: "http://host.test",
  HSM_COMPANY_API_BEARER_TOKEN: "test-bearer",
  HSM_COMPANY_ID: company,
  HSM_COMPANY_PRINCIPAL_COMPANY_ID: company,
  HSM_COMPANY_PRINCIPAL_TOKEN: "test-principal",
  HSM_COMPANY_DESKTOP_RUN_ID: run,
  HSM_COMPANY_DESKTOP_RUN_GRANT: "test-grant",
  HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE: "test-signature",
};

test("native bootstrap discovers adapter identity through authenticated company status", async () => {
  const config = await discoverDesktopMcpConfig(env, async (url, init) => {
    assert.equal(String(url), `http://host.test/api/company/companies/${company}/desktop/local-status`);
    assert.equal(new Headers(init?.headers).get("x-hsm-principal-token"), "test-principal");
    assert.equal(init?.redirect, "error");
    return Response.json({ schema: "hsm.company_os.desktop_local_status.v1", company_id: company,
      configured: true, authorized_for_principal: true, adapter: { adapter_id: adapter, generation: 4, status: "healthy" } });
  });
  assert.equal(config.adapterId, adapter);
  assert.equal(config.adapterGeneration, 4);
  assert.equal(config.runGrant, "test-grant");
});

test("native bootstrap refuses foreign company, unauthorized principal, and stopped adapters", async () => {
  for (const change of [{ company_id: run }, { authorized_for_principal: false }, { adapter: { adapter_id: adapter, generation: 4, status: "stopped" } }]) {
    await assert.rejects(discoverDesktopMcpConfig(env, async () => Response.json({
      schema: "hsm.company_os.desktop_local_status.v1", company_id: company, configured: true, authorized_for_principal: true,
      adapter: { adapter_id: adapter, generation: 4, status: "healthy" }, ...change,
    })));
  }
});

test("observe forwards the explicitly chosen app and preserves its observation", async () => {
  const observed = { frame_id: frame, display: { content: { target_bundle_id: "com.apple.TextEdit", tree: [{ node_ref: "root" }] } } };
  const client = new CompanyOsDesktopClient({ apiBase: "http://host.test", companyId: company,
    principalCompanyId: company, bearerToken: "test", principalToken: "test", runId: run,
    runGrant: "test", runGrantSignature: "test", adapterId: adapter, adapterGeneration: 1 }, {
    fetchImpl: async (url, init) => {
      if (String(url).endsWith("/readiness")) return Response.json({ schema: "hsm.company_os.desktop_control_readiness.v1",
        healthy: true, company_id: company, run_id: run, adapter_id: adapter, adapter_generation: 1 });
      if (String(url).endsWith("/observe")) {
        assert.equal(JSON.parse(String(init?.body)).target_bundle_id, "com.apple.TextEdit");
        return Response.json(observed);
      }
      return Response.json({ accepted: true });
    },
  });
  assert.deepEqual(await client.observe({ idempotency_key: "native-observe", target_bundle_id: "com.apple.TextEdit" }), observed);
});

test("native image is delivered as MCP image with accessible node text alongside it", () => {
  const value = { frame_id: frame, display: { content: { screenshot: { mime_type: "image/jpeg", base64: "AQID" }, tree: [{ node_ref: "root" }] } } };
  const result = desktopResult(value);
  assert.deepEqual(result.content[1], { type: "image", data: "AQID", mimeType: "image/jpeg" });
  assert.equal(result.content[0].type, "text");
  const text = result.content[0] as { type: "text"; text: string };
  assert.match(text.text, /root/);
  assert.doesNotMatch(text.text, /AQID/);
  assert.equal(value.display.content.screenshot.base64, "AQID", "formatting must not mutate original evidence");
});
