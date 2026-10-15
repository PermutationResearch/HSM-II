import assert from "node:assert/strict";
import test from "node:test";
import { NextRequest } from "next/server.js";

process.env.HSM_CONSOLE_URL = "http://company-list-integration.test";
process.env.HSM_OPERATOR_AUTH_OPEN = "1";
process.env.NODE_ENV = "development";
delete process.env.OPERATOR_SECRET;
const { GET, HEAD } = await import("../app/api/company/[[...path]]/route.ts");
const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

test("legacy company sessions forward a company-bound listing for GET and HEAD", async () => {
  const before = globalThis.fetch;
  const requests = [];
  globalThis.fetch = async (_url, init) => {
    requests.push(new Headers(init.headers));
    return Response.json([{ id: companyId }]);
  };
  try {
    for (const [method, handler] of [["GET", GET], ["HEAD", HEAD]]) {
      const request = new NextRequest("http://console.test/api/company/companies", {
        method,
        headers: { cookie: `hsm_principal_token=integration-principal; hsm_principal_company_id=${companyId}` },
      });
      const response = await handler(request, { params: Promise.resolve({ path: ["companies"] }) });
      assert.equal(response.status, 200, `${method} listing should reach the host`);
    }
    assert.equal(requests.length, 2);
    for (const headers of requests) {
      assert.equal(headers.get("x-hsm-principal-token"), "integration-principal");
      assert.equal(headers.get("x-hsm-principal-company-id"), companyId);
    }
  } finally {
    globalThis.fetch = before;
  }
});
