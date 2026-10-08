import assert from "node:assert/strict";
import test from "node:test";
import { applicationOperation } from "./application-client.js";
import { CompanyOsMcpClient } from "./client.js";

const token = { companyId: "company-a", extensionId: "application-host", extensionVersion: "1.0.0" };
const params = { namespace: "apps", application_id: "counter", expected_version: 2,
  action: { action: "call", function: "increment", input: null }, confirm: true };

test("application calls preserve scoped authority and forward server results without exposing tokens", async () => {
  let requestBody: Record<string, unknown> | undefined;
  const result = { output: 3, valueVersion: 3, mutated: true };
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-a",
    approvalMode: "strict", fetchImpl: async (url, init) => {
      assert.equal(new URL(String(url)).pathname, "/api/company/companies/company-a/extensions/applications");
      assert.equal(init?.method, "POST");
      requestBody = JSON.parse(String(init?.body)) as Record<string, unknown>;
      return new Response(JSON.stringify(result), { status: 200, headers: { "content-type": "application/json" } });
    } });
  assert.deepEqual(await applicationOperation(client, params, () => token), result);
  assert.equal(typeof requestBody?.invocationId, "string");
  assert.deepEqual(requestBody?.input, { operation: "application", namespace: "apps", applicationId: "counter",
    expectedVersion: 2, action: params.action });
  assert.deepEqual(requestBody?.token, token);
  assert.equal(JSON.stringify(result).includes("token"), false);
});

test("application operations refuse missing approval and foreign tenant before HTTP", async () => {
  let requests = 0;
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-a",
    approvalMode: "strict", fetchImpl: async () => { requests++; throw new Error("unexpected HTTP"); } });
  await assert.rejects(applicationOperation(client, { ...params, confirm: false }, () => token), /Approval confirmation required/);
  await assert.rejects(applicationOperation(client, params, () => ({ ...token, companyId: "company-b" })), /another company/);
  assert.equal(requests, 0);
});

test("application CAS refusal remains a failure rather than claimed installation", async () => {
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-a",
    approvalMode: "permissive", fetchImpl: async () => new Response(JSON.stringify({ error: "application CAS conflict" }),
      { status: 422, headers: { "content-type": "application/json" } }) });
  await assert.rejects(applicationOperation(client, params, () => token), /application CAS conflict/);
});

test("inspection needs read authority but no mutation approval", async () => {
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-a",
    approvalMode: "strict", fetchImpl: async (url, init) => {
      assert.equal(init?.method, "GET");
      assert.equal(new URL(String(url)).searchParams.get("applicationId"), "counter");
      return new Response(JSON.stringify({ entry: null }), { status: 200, headers: { "content-type": "application/json" } });
    } });
  assert.deepEqual(await applicationOperation(client, { namespace: "apps", application_id: "counter",
    action: { action: "inspect" } }, () => token), { entry: null });
});

test("candidate preview reaches validation without granting mutation approval", async () => {
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-a",
    approvalMode: "strict", fetchImpl: async (_url, init) => {
      const request = JSON.parse(String(init?.body));
      assert.equal(request.input.action.action, "preview");
      return new Response(JSON.stringify({ accepted: true, mutated: false }), { headers: { "content-type": "application/json" } });
    } });
  assert.deepEqual(await applicationOperation(client, { ...params, confirm: false, action: { action: "preview", program: {}, checks: [] } }, () => token),
    { accepted: true, mutated: false });
});
