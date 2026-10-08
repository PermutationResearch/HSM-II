import test from "node:test";
import assert from "node:assert/strict";
import { NextRequest } from "next/server";
import { verifyOperatorCandidate } from "../app/lib/auth.ts";
import { chatRateLimitDisabled, chatRateLimitFromRequest } from "../app/lib/strict-security.ts";
import { POST } from "../app/api/agent-chat-refine/route.ts";
import { companyOsServerFetch, withCompanyOsPrincipal } from "../app/lib/company-os-server-auth.ts";

function withEnv(values, fn) {
  return async () => {
    const previous = Object.fromEntries(Object.keys(values).map(key => [key, process.env[key]]));
    try { Object.assign(process.env, values); await fn(); }
    finally { for (const [key, value] of Object.entries(previous)) { if (value === undefined) delete process.env[key]; else process.env[key] = value; } }
  };
}
test("Unicode operator candidates refuse cleanly", withEnv({ OPERATOR_SECRET: "abcd" }, () => {
  assert.equal(verifyOperatorCandidate("éééé"), false);
  assert.equal(verifyOperatorCandidate("abcd"), true);
}));
test("production cannot disable chat limits", withEnv({ NODE_ENV: "production", HSM_CHAT_RATE_LIMIT_DISABLED: "1" }, () => {
  assert.equal(chatRateLimitDisabled(), false);
}));
test("untrusted IP headers cannot rotate chat buckets", withEnv({ NODE_ENV: "test", HSM_TRUST_PROXY: "0", HSM_CHAT_RATE_LIMIT_DISABLED: "0", HSM_CHAT_RATE_LIMIT_COUNT: "1", UPSTASH_REDIS_REST_URL: "", UPSTASH_REDIS_REST_TOKEN: "" }, async () => {
  const scope = `spoof-${crypto.randomUUID()}`;
  for (const [ip, ok] of [["192.0.2.1", true], ["192.0.2.2", false]]) {
    const req = new NextRequest("http://localhost", { headers: { "x-real-ip": ip, "x-forwarded-for": ip } });
    assert.equal((await chatRateLimitFromRequest(req, scope, null)).ok, ok);
  }
}));
test("refiner rejects oversized undeclared streaming bodies before parsing", withEnv({ OPERATOR_SECRET: "bounded-test", HSM_STRICT_SECURITY_MODE: "0" }, async () => {
  const req = new NextRequest("http://localhost/api/agent-chat-refine", {
    method: "POST", headers: { authorization: "Bearer bounded-test" }, duplex: "half",
    body: new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode(JSON.stringify({ message: "test", unused: "x".repeat(25 * 1024) }))); controller.close(); } }),
  });
  assert.equal((await POST(req)).status, 413);
}));


test("sensitive company reads forward only the bound server principal", withEnv({ HSM_COMPANY_API_BEARER_TOKEN: "transport" }, async () => {
  const original = globalThis.fetch;
  const requests = [];
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const otherCompany = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const base = process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847";
  globalThis.fetch = async (_url, init) => { requests.push(new Headers(init.headers)); return Response.json({}); };
  try {
    await withCompanyOsPrincipal("principal", async () => {
      for (const resource of ["goals", "memory"]) {
        await companyOsServerFetch(`${base}/api/company/companies/${companyId}/${resource}`);
      }
      await companyOsServerFetch(`${base}/api/company/companies/${otherCompany}/memory`);
    }, companyId);
    for (const headers of requests.slice(0, 2)) {
      assert.equal(headers.get("authorization"), "Bearer transport");
      assert.equal(headers.get("x-hsm-principal-token"), "principal");
    }
    assert.equal(requests[2].get("x-hsm-principal-token"), null);
  } finally { globalThis.fetch = original; }
}));
