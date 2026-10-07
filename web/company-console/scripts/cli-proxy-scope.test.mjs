import assert from "node:assert/strict";
import test from "node:test";

import { NextRequest } from "next/server.js";

process.env.HSM_COMPANY_API_BEARER_TOKEN = "cli-proxy-scope-transport";
process.env.HSM_CONSOLE_URL = "http://upstream.test:3847";

const { proxy } = await import("../app/lib/cli-proxy-server.ts");

const A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const TASK = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
// Shaped like an access token; Company OS, not the proxy, decides whether it is one.
const TOKEN = "z".repeat(40);

/** Run one CLI request; `taskOwner` answers the task-company lookup. */
async function call(path, { method = "GET", company = A, body, taskOwner = A, token = TOKEN } = {}) {
  const originalFetch = globalThis.fetch;
  const upstream = [];
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url.endsWith(`/api/company/tasks/${TASK}/company`)) {
      return Response.json({ task_id: TASK, company_id: taskOwner });
    }
    upstream.push({ url, headers: new Headers(init.headers) });
    return Response.json({ ok: true });
  };
  try {
    const url = new URL(`http://console.test/api/cli-proxy/${path}`);
    const headers = { authorization: `Bearer ${token}` };
    if (company) headers["x-hsm-principal-company-id"] = company;
    if (body) headers["content-type"] = "application/json";
    const response = await proxy(
      new NextRequest(url, { method, headers, body: body ? JSON.stringify(body) : undefined }),
      { params: Promise.resolve({ path: url.pathname.split("/").filter(Boolean).slice(2) }) },
    );
    return { status: response.status, json: await response.json(), upstream };
  } finally {
    globalThis.fetch = originalFetch;
  }
}

test("an outside agent's access token is refused before Company OS sees it", async () => {
  const result = await call(`api/company/companies/${A}/memory`, { token: `hsmaa_${"a".repeat(64)}` });
  assert.equal(result.status, 403, "agent-app tokens are issued for the MCP bridge only");
  assert.equal(result.json.code, "agent_app_token_refused");
  assert.deepEqual(result.upstream, []);
});

test("a CLI request that names no company is refused before Company OS sees it", async () => {
  const result = await call(`api/company/companies/${A}/memory`, { company: null });
  assert.equal(result.status, 401);
  assert.equal(result.json.code, "cli_company_binding_required");
  assert.deepEqual(result.upstream, []);
});

test("the CLI proxy never serves the every-tenant company listing", async () => {
  const result = await call("api/company/companies");
  assert.equal(result.status, 403, "GET /api/company/companies lists every tenant behind the host bearer");
  assert.equal(result.json.code, "cli_scope_refused");
  assert.deepEqual(result.upstream, []);
});

test("the CLI proxy refuses company bootstrap, which mints an owner token", async () => {
  const result = await call("api/company/companies", { method: "POST", body: { slug: "x" } });
  assert.equal(result.status, 403);
  assert.deepEqual(result.upstream, []);
});

test("a path naming another company is refused", async () => {
  const result = await call(`api/company/companies/${B}/memory`);
  assert.equal(result.status, 403);
  assert.deepEqual(result.upstream, []);
});

test("a company_id query naming another company is refused", async () => {
  const result = await call(`api/company/companies/${A}/tasks?company_id=${B}`);
  assert.equal(result.status, 403);
  assert.deepEqual(result.upstream, []);
});

test("a task owned by another company is refused", async () => {
  const result = await call(`api/company/tasks/${TASK}/context`, { taskOwner: B });
  assert.equal(result.status, 403);
  assert.deepEqual(result.upstream, []);
});

test("identity routes are never reachable through the CLI proxy", async () => {
  const result = await call(`api/company/companies/${A}/human-access/principal-exchange`, { method: "POST", body: {} });
  assert.equal(result.status, 403);
  assert.deepEqual(result.upstream, []);
});

test("a route whose company the proxy cannot name is refused", async () => {
  const result = await call(`api/company/email/operator-queue/${TASK}/propose-reply`, {
    method: "POST",
    body: { suggested_reply: "hi" },
  });
  assert.equal(result.status, 403);
  assert.deepEqual(result.upstream, []);
});

test("hitl calls must name the session's company", async () => {
  const other = await call(`api/company/hitl/preferences?company_id=${B}`);
  assert.equal(other.status, 403);
  assert.deepEqual(other.upstream, []);
  const missing = await call("api/company/hitl/should-pause", { method: "POST", body: { action_kind: "x" } });
  assert.equal(missing.status, 403);
  const own = await call("api/company/hitl/should-pause", { method: "POST", body: { company_id: A, action_kind: "x" } });
  assert.equal(own.status, 200);
  assert.equal(own.upstream.length, 1);
});

test("in-company requests are forwarded with the token bound to the session's company", async () => {
  for (const path of [
    `api/company/companies/${A}/memory`,
    `api/company/tasks/${TASK}/context`,
    "api/company/operator-vocabulary",
  ]) {
    const result = await call(path, { company: A.toUpperCase() });
    assert.equal(result.status, 200, path);
    assert.equal(result.upstream.length, 1, path);
    const headers = result.upstream[0].headers;
    assert.equal(headers.get("authorization"), "Bearer cli-proxy-scope-transport", path);
    assert.equal(headers.get("x-hsm-principal-token"), TOKEN, path);
    assert.equal(headers.get("x-hsm-principal-company-id"), A, path);
  }
});
