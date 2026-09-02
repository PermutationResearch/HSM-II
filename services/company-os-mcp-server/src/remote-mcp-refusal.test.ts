import assert from "node:assert/strict";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";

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
