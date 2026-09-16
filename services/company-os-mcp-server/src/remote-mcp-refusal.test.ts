import assert from "node:assert/strict";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import {
  startCompanyOsRemoteMcpHttpServer,
} from "./http-mcp-server.js";
import type { CompanyOsRemoteMcpConfig } from "./remote-mcp-config.js";

function refusalConfig(): CompanyOsRemoteMcpConfig {
  return {
    apiBase: "http://company-os.test",
    apiBearerToken: "api-secret",
    companyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    actor: "company-principal",
    approvalMode: "strict",
    inboundToken: "grok-secret",
    host: "127.0.0.1",
    port: 0,
    path: "/mcp",
    maxBodyBytes: 256 * 1024,
    maxRequestsPerMinute: 100,
    maxSessions: 4,
    sessionIdleTtlMs: 60_000,
    maxRateLimitKeys: 8,
    toolScope: new Set(["company_os_health"]),
    allowMutations: false,
    allowedHosts: [],
    allowedOrigins: [],
  };
}

test("remote refusal receipts use the bound Company OS governance route", async () => {
  let requestUrl = "";
  let requestInit: RequestInit | undefined;
  const client = new CompanyOsMcpClient({
    apiBase: "http://company-os.test",
    bearerToken: "api-secret",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    defaultCompanyId: "company-1",
    actor: "company-principal",
    fetchImpl: async (input, init = {}) => {
      requestUrl = String(input);
      requestInit = init;
      return new Response(JSON.stringify({ event: { id: "receipt-1" } }), {
        status: 201,
        headers: { "content-type": "application/json" },
      });
    },
  });

  await client.recordRemoteMcpRefusal({
    companyId: "company-1",
    requestId: "00000000-0000-4000-8000-000000000001",
    code: "remote_mcp_cross_company",
    status: 403,
    toolName: "company_os_get_company",
  });

  assert.equal(
    requestUrl,
    "http://company-os.test/api/company/companies/company-1/governance/events",
  );
  const headers = new Headers(requestInit?.headers);
  assert.equal(headers.get("authorization"), "Bearer api-secret");
  assert.equal(headers.get("x-hsm-principal-token"), "principal-secret");
  assert.equal(headers.get("x-hsm-principal-company-id"), "company-1");
  assert.deepEqual(JSON.parse(String(requestInit?.body)), {
    actor: "company-principal",
    action: "tool_admission_refused",
    subject_type: "remote_mcp",
    subject_id: "00000000-0000-4000-8000-000000000001",
    payload: {
      code: "remote_mcp_cross_company",
      http_status: 403,
      tool: "company_os_get_company",
      transport: "mcp_streamable_http",
    },
  });
});

test("remote refusal stays authoritative when the receipt sink fails", async () => {
  const failures: string[] = [];
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: refusalConfig(),
    loadAuthFiles: false,
    recordRefusal: async () => {
      throw new Error("governance sink unavailable");
    },
    onRefusalReceiptFailure: (observation) => failures.push(observation.code),
  });

  try {
    const address = server.httpServer.address();
    assert.ok(address && typeof address !== "string");
    const response = await fetch(`http://127.0.0.1:${address.port}/mcp`, {
      method: "POST",
      headers: {
        authorization: "Bearer grok-secret",
        "content-type": "application/json",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: {
          name: "company_os_health",
          arguments: { company_id: "company-2" },
        },
      }),
    });

    assert.equal(response.status, 403);
    for (let attempt = 0; attempt < 10 && failures.length === 0; attempt += 1) {
      await new Promise((resolve) => setImmediate(resolve));
    }
    assert.deepEqual(failures, ["remote_mcp_cross_company"]);
    assert.equal(server.refusalReceiptFailures(), 1);
  } finally {
    await server.close();
  }
});
