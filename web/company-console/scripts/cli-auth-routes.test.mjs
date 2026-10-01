import assert from "node:assert/strict";
import test from "node:test";

import { NextRequest } from "next/server.js";

process.env.OPERATOR_SECRET = "cli-route-test-secret";
process.env.HSM_COMPANY_API_BEARER_TOKEN = "cli-route-internal-transport";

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
  const response = await startDeviceAuthorization(new Request("http://console.test/api/cli-auth/device", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ client_id: "companyos-cli", company: "acme", scopes: ["company_os:tasks"] }),
  }));
  assert.equal(response.status, 200);
  const body = await response.json();
  assert.equal(new URL(body.verification_uri).searchParams.get("company"), "acme");
  const review = await reviewDeviceAuthorization(new NextRequest(`http://console.test/api/cli-auth/authorize?user_code=${body.user_code}`, {
    headers: { cookie: "op_token=cli-route-test-secret" },
  }));
  assert.equal(review.status, 200);
  assert.deepEqual((await review.json()).scopes, ["company_os:tasks"]);
});

test("CLI proxy checks the session before lending transport and strips unrelated headers", async () => {
  const originalFetch = globalThis.fetch;
  let forwarded;
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const accessToken = "a".repeat(48);
  globalThis.fetch = async (input, init) => {
    if (String(input).endsWith("/api/company/cli-auth/session")) {
      assert.equal(new Headers(init.headers).get("authorization"), "Bearer cli-route-internal-transport");
      assert.deepEqual(JSON.parse(init.body), { company_id: companyId, refresh_token: accessToken });
      return Response.json({ authenticated: true, company_id: companyId, scopes: ["company_os:tasks"] });
    }
    forwarded = { input: String(input), init };
    return Response.json({ ok: true });
  };
  try {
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
    assert.equal(forwarded.input, `http://127.0.0.1:3847/api/company/companies/${companyId}/tasks?state=open`);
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

test("CLI proxy refuses a token-shaped string, global broker routes and another company", async () => {
  const originalFetch = globalThis.fetch;
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const otherCompany = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const token = "a".repeat(48);
  const calls = [];
  globalThis.fetch = async (input) => {
    calls.push(String(input));
    return Response.json({ error: "invalid credential" }, { status: 401 });
  };
  try {
    const headers = { authorization: `Bearer ${token}`, "x-hsm-principal-company-id": companyId };
    const tasks = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/tasks`, { headers }), {
      params: Promise.resolve({ path: ["api", "company", "companies", companyId, "tasks"] }),
    });
    assert.equal(tasks.status, 401);
    assert.deepEqual(calls, ["http://127.0.0.1:3847/api/company/cli-auth/session"]);

    const global = await proxy(new NextRequest("http://console.test/api/cli-proxy/api/company/companies", { headers }), {
      params: Promise.resolve({ path: ["api", "company", "companies"] }),
    });
    assert.equal(global.status, 403);
    const crossCompany = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${otherCompany}/tasks`, { headers }), {
      params: Promise.resolve({ path: ["api", "company", "companies", otherCompany, "tasks"] }),
    });
    assert.equal(crossCompany.status, 403);
    const bootstrap = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/human-access/invitations`, { headers }), {
      params: Promise.resolve({ path: ["api", "company", "companies", companyId, "human-access", "invitations"] }),
    });
    assert.equal(bootstrap.status, 403);
    const approvalDecision = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/workflow-approvals/id/decision`, {
      method: "POST", headers,
    }), {
      params: Promise.resolve({ path: ["api", "company", "companies", companyId, "workflow-approvals", "id", "decision"] }),
    });
    assert.equal(approvalDecision.status, 403);
    const operatorCanary = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/operator/canary`, {
      method: "POST", headers,
    }), {
      params: Promise.resolve({ path: ["api", "company", "companies", companyId, "operator", "canary"] }),
    });
    assert.equal(operatorCanary.status, 403);
    const queryCrossCompany = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/tasks?company_id=${otherCompany}`, { headers }), {
      params: Promise.resolve({ path: ["api", "company", "companies", companyId, "tasks"] }),
    });
    assert.equal(queryCrossCompany.status, 403);
    const duplicateQueryCompany = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/tasks?company_id=${companyId}&company_id=${otherCompany}`, { headers }), {
      params: Promise.resolve({ path: ["api", "company", "companies", companyId, "tasks"] }),
    });
    assert.equal(duplicateQueryCompany.status, 403);
    assert.equal(calls.length, 1, "refused paths never receive the service bearer");
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("CLI proxy does not treat an impossible host 200 as authenticated", async () => {
  const originalFetch = globalThis.fetch;
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const token = "a".repeat(48);
  let calls = 0;
  globalThis.fetch = async () => {
    calls += 1;
    return Response.json({ authenticated: true, company_id: companyId, scopes: [] });
  };
  try {
    const response = await proxy(new NextRequest(`http://console.test/api/cli-proxy/api/company/companies/${companyId}/tasks`, {
      headers: { authorization: `Bearer ${token}`, "x-hsm-principal-company-id": companyId },
    }), { params: Promise.resolve({ path: ["api", "company", "companies", companyId, "tasks"] }) });
    assert.equal(response.status, 401);
    assert.equal(calls, 1);
  } finally {
    globalThis.fetch = originalFetch;
  }
});
