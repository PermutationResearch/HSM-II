import assert from "node:assert/strict";
import test from "node:test";

import { NextRequest } from "next/server.js";

process.env.OPERATOR_SECRET = "cli-route-test-secret";
process.env.HSM_COMPANY_API_BEARER_TOKEN = "cli-route-internal-transport";
process.env.HSM_CONSOLE_URL = "http://host.test";

const { GET: reviewDeviceAuthorization, POST: authorize } = await import("../app/api/cli-auth/authorize/route.ts");
const { POST: startDeviceAuthorization } = await import("../app/api/cli-auth/device/route.ts");
const cliProxyRoute = await import("../app/api/cli-proxy/[[...path]]/route.ts");
const { proxy } = await import("../app/lib/cli-proxy-server.ts");

test("CLI proxy route exports only Next-supported route fields", () => {
  const allowed = new Set([
    "GET",
    "POST",
    "PATCH",
    "PUT",
    "DELETE",
    "HEAD",
    "OPTIONS",
    "config",
    "dynamic",
    "dynamicParams",
    "revalidate",
    "fetchCache",
    "runtime",
    "preferredRegion",
    "maxDuration",
  ]);
  assert.deepEqual(Object.keys(cliProxyRoute).filter((name) => !allowed.has(name)), []);
});

test("CLI approval keeps the Console operator gate and refuses malformed or cross-origin requests", async () => {
  const unauthenticated = await authorize(new NextRequest("http://console.test/api/cli-auth/authorize", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: "{}",
  }));
  assert.equal(unauthenticated.status, 401);

  const malformed = await authorize(new NextRequest("http://console.test/api/cli-auth/authorize", {
    method: "POST",
    headers: { "content-type": "application/json", cookie: "op_token=cli-route-test-secret" },
    body: "{}",
  }));
  assert.equal(malformed.status, 400);
  assert.deepEqual(await malformed.json(), { state: "S-REQ-INVALID", code: "invalid_request" });

  const crossOrigin = await authorize(new NextRequest("http://console.test/api/cli-auth/authorize", {
    method: "POST",
    headers: {
      "content-type": "application/json",
      cookie: "op_token=cli-route-test-secret; hsm_human_device=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
      origin: "https://attacker.example",
    },
    body: "{}",
  }));
  assert.equal(crossOrigin.status, 403);
});

test("device authorization carries the requested company into browser selection", async () => {
  const originalFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (input, init = {}) => {
    calls.push({ url: String(input), init });
    if (String(input).endsWith("/device-authorizations")) {
      return Response.json({ device_code: "host-device-code", user_code: "ABCD-EFGH", expires_in: 600, interval: 5 });
    }
    return Response.json({ state: "pending", scopes: [
      "company_os:connectors", "company_os:customers", "company_os:memory", "company_os:tasks",
      "company_os:tools", "company_os:validation", "company_os:workspace_files",
    ] });
  };
  try {
    const response = await startDeviceAuthorization(new Request("http://console.test/api/cli-auth/device", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ client_id: "companyos-cli", company: "acme", scopes: [
        "company_os:tasks", "company_os:memory", "company_os:customers", "company_os:connectors",
        "company_os:tools", "company_os:workspace_files", "company_os:validation",
      ] }),
    }));
    assert.equal(response.status, 200, JSON.stringify(calls.map((call) => call.url)));
    const body = await response.json();
    assert.equal(new URL(body.verification_uri).searchParams.get("company"), "acme");
    assert.equal(body.user_code, "ABCD-EFGH");
    const review = await reviewDeviceAuthorization(new NextRequest(`http://console.test/api/cli-auth/authorize?user_code=${body.user_code}`, {
      headers: { cookie: "op_token=cli-route-test-secret" },
    }));
    assert.equal(review.status, 200, JSON.stringify({ calls: calls.map((call) => call.url), body: await review.clone().json() }));
    assert.equal((await review.json()).fixed_scope_set, true);
    assert.equal(calls.length, 2);
    assert.ok(calls.every((call) => new Headers(call.init.headers).get("authorization") === "Bearer cli-route-internal-transport"));
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("CLI proxy replaces caller authority and strips unrelated headers", async () => {
  const originalFetch = globalThis.fetch;
  let forwarded;
  globalThis.fetch = async (input, init) => {
    forwarded = { input: String(input), init };
    return Response.json({ ok: true });
  };
  try {
    const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const accessToken = "a".repeat(48);
    const response = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/tasks?state=open`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${accessToken}`,
        "content-type": "application/json",
        cookie: "op_token=must-not-forward",
        "x-forwarded-for": "203.0.113.7",
        "x-hsm-principal-company-id": companyId.toUpperCase(),
        "x-hsm-principal-token": "forged-principal",
        "x-hsm-request-id": "request-1",
      },
      body: JSON.stringify({ title: "Test" }),
    }), { params: Promise.resolve({ path: ["api", "company", "companies", companyId, "tasks"] }) });
    assert.equal(response.status, 200);
    assert.ok(forwarded);
    assert.equal(forwarded.input, `http://host.test/api/company/companies/${companyId}/tasks?state=open`);
    const headers = new Headers(forwarded.init.headers);
    assert.equal(headers.get("authorization"), "Bearer cli-route-internal-transport");
    assert.equal(headers.get("x-hsm-principal-token"), accessToken);
    assert.equal(headers.get("x-hsm-principal-company-id"), companyId);
    assert.equal(headers.get("x-hsm-request-id"), "request-1");
    assert.equal(headers.has("cookie"), false);
    assert.equal(headers.has("x-forwarded-for"), false);
  } finally {
    globalThis.fetch = originalFetch;
  }
});
