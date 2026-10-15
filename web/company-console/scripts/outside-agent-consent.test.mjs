import assert from "node:assert/strict";
import test from "node:test";
import { OutsideAgentBodyLimitError, outsideAgentConsent, readOutsideAgentBody } from "../app/lib/outside-agent-consent-server.ts";
import { outsideAgentCallback } from "../app/lib/outside-agent-consent.ts";

const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const requestId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const grantId = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const device = { deviceId: "browser-device", humanIdentityId: "signed-in-human" };
const preview = { request_id: requestId, client_name: "Example agent", client_id: "registered-client", redirect_uri: "https://client.test/callback?fixed=value", resource: "https://company.test/mcp", device_id: "desktop-device", status: "pending" };
const callback = "https://client.test/callback?fixed=value&code=short-lived-code&state=opaque-state";

function request(payload = {}, headers = {}) {
  return new Request("https://console.test/api/outside-agents", { method: "POST", headers: { origin: "https://console.test", "content-type": "application/json", ...headers }, body: JSON.stringify({ company_id: companyId, request_id: requestId, decision: "approve", mode: "read_only", project_ids: null, ...payload }) });
}

function dependencies(overrides = {}) {
  const calls = [];
  return {
    calls,
    resolveDevice: async () => device,
    request: async (identity, company, suffix, body) => {
      calls.push({ identity, company, suffix, body });
      return { status: 200, body: suffix.endsWith("/decision") ? { redirect_to: callback } : preview };
    },
    ...overrides,
  };
}

test("approval resolves the browser human and forwards only the selected permissions", async () => {
  const deps = dependencies();
  const response = await outsideAgentConsent(request({ mode: "manage_chats", project_ids: ["project-1"], redirect_uri: "https://attacker.test" }), deps);
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), { redirect_to: callback });
  assert.deepEqual(deps.calls, [
    { identity: device, company: companyId, suffix: `/requests/${requestId}`, body: undefined },
    { identity: device, company: companyId, suffix: `/requests/${requestId}/decision`, body: { decision: "approve", mode: "manage_chats", project_ids: ["project-1"] } },
  ]);
  assert.equal(response.headers.get("cache-control"), "no-store");
});

test("missing human sign-in never reaches host authority", async () => {
  const deps = dependencies({ resolveDevice: async () => { throw new Error("No signed-in device"); } });
  const response = await outsideAgentConsent(request(), deps);
  assert.equal(response.status, 401);
  assert.equal((await response.json()).code, "device_session_required");
  assert.equal(deps.calls.length, 0);
});

test("cross-origin and missing-origin mutations are refused before resolving authority", async () => {
  const deps = dependencies({ resolveDevice: async () => assert.fail("must not resolve identity") });
  for (const origin of ["https://attacker.test", "null", ""]) {
    const response = await outsideAgentConsent(request({}, { origin }), deps);
    assert.equal(response.status, 403, origin);
  }
  assert.equal((await outsideAgentConsent(request({}, { "sec-fetch-site": "cross-site" }), deps)).status, 403);
});

test("invalid and oversized path IDs and project bounds never reach host", async () => {
  const deps = dependencies({ resolveDevice: async () => assert.fail("must not resolve identity") });
  for (const payload of [
    { company_id: "../other-company" }, { request_id: `${requestId}/decision` }, { request_id: "x".repeat(10000) },
    { mode: "owner" }, { project_ids: ["project\nforged"] }, { project_ids: Array(101).fill("project") },
    { project_ids: ["x".repeat(129)] }, { project_ids: "all" },
  ]) assert.equal((await outsideAgentConsent(request(payload), deps)).status, 400);
});

test("empty project limit remains an explicit no-project grant", async () => {
  const deps = dependencies();
  assert.equal((await outsideAgentConsent(request({ project_ids: [] }), deps)).status, 200);
  assert.deepEqual(deps.calls.at(-1).body.project_ids, []);
});

test("expired, denied and already-approved previews cannot create another decision", async () => {
  for (const status of ["expired", "denied", "approved"]) {
    const deps = dependencies({ request: async () => ({ status: 200, body: { ...preview, status } }) });
    const response = await outsideAgentConsent(request(), deps);
    assert.equal(response.status, 409, status);
    assert.equal((await response.json()).code, status);
  }
});

test("host refusal remains a refusal without redirecting", async () => {
  const deps = dependencies({ request: async () => ({ status: 403, body: { error: "Owner or admin required" } }) });
  const response = await outsideAgentConsent(request(), deps);
  assert.equal(response.status, 403);
  assert.equal((await response.json()).redirect_to, undefined);
});

test("callback must preserve stored origin, path and query, with only OAuth response parameters", () => {
  assert.equal(outsideAgentCallback(preview, callback, "approve"), callback);
  for (const value of [
    "https://attacker.test/callback?fixed=value&code=x", "https://client.test/other?fixed=value&code=x",
    "https://client.test/callback?fixed=changed&code=x", "https://client.test/callback?fixed=value&code=x&next=https://attacker.test",
    "https://client.test/callback?fixed=value&code=x&code=y", "https://client.test/callback?fixed=value&code=x#fragment",
    "javascript:alert(1)", "https://user:password@client.test/callback?fixed=value&code=x",
    "https://client.test/callback?fixed=value&error=access_denied",
  ]) assert.equal(outsideAgentCallback(preview, value, "approve"), null, value);
});

test("denial returns only a verified access_denied callback", async () => {
  const denyCallback = "https://client.test/callback?fixed=value&error=access_denied&state=opaque-state";
  const deps = dependencies();
  const original = deps.request;
  deps.request = async (...args) => args[2].endsWith("/decision") ? { status: 200, body: { redirect_to: denyCallback } } : original(...args);
  const response = await outsideAgentConsent(request({ decision: "deny" }), deps);
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), { redirect_to: denyCallback });
});

test("a bad host callback does not become browser navigation", async () => {
  const deps = dependencies();
  const original = deps.request;
  deps.request = async (...args) => args[2].endsWith("/decision") ? { status: 200, body: { redirect_to: "https://attacker.test" } } : original(...args);
  const response = await outsideAgentConsent(request(), deps);
  assert.equal(response.status, 502);
  assert.equal((await response.json()).code, "callback_invalid");
});

test("management and revocation use fixed host paths under the signed-in company", async () => {
  const deps = dependencies();
  const listed = await outsideAgentConsent(new Request(`https://console.test/api/outside-agents?company_id=${companyId}`), deps);
  assert.equal(listed.status, 200);
  const revoked = await outsideAgentConsent(request({ action: "revoke", grant_id: grantId, request_id: null }), deps);
  assert.equal(revoked.status, 200);
  assert.equal(deps.calls[0].suffix, "");
  assert.equal(deps.calls[1].suffix, `/grants/${grantId}/revoke`);
  assert.equal(deps.calls[1].identity, device);
});

test("the production route requires operator auth and explicit browser human cookie", async () => {
  process.env.OPERATOR_SECRET = "outside-agent-route-secret";
  const { GET } = await import("../app/api/outside-agents/route.ts");
  const url = `https://console.test/api/outside-agents?company_id=${companyId}&request_id=${requestId}`;
  assert.equal((await GET(new Request(url))).status, 401);
  const result = await GET(new Request(url, { headers: { cookie: "op_token=outside-agent-route-secret; hsm_principal_token=owner-cookie" } }));
  assert.equal(result.status, 401);
  assert.equal((await result.json()).code, "device_session_required");
});

function countedStream(chunks) {
  const counts = { pulls: 0, cancelled: false };
  const body = new ReadableStream({
    pull(controller) {
      const chunk = chunks[counts.pulls++];
      if (chunk) controller.enqueue(chunk);
      else controller.close();
    },
    cancel() { counts.cancelled = true; },
  }, { highWaterMark: 0 });
  return { body, counts };
}

test("oversized consent bodies are cancelled while streaming before authority resolution", async () => {
  const source = countedStream([new Uint8Array(8192), new Uint8Array(8193), new Uint8Array(100_000)]);
  const req = new Request("https://console.test/api/outside-agents", {
    method: "POST", headers: { origin: "https://console.test", "content-type": "application/json" },
    body: source.body, duplex: "half",
  });
  const deps = dependencies({ resolveDevice: async () => assert.fail("must not resolve identity") });
  const response = await outsideAgentConsent(req, deps);
  assert.equal(response.status, 413);
  assert.deepEqual(source.counts, { pulls: 2, cancelled: true });
});

test("upstream body limit counts UTF-8 bytes and cancels excess data without buffering the rest", async () => {
  const encoder = new TextEncoder();
  const source = countedStream([encoder.encode("é".repeat(200_000)), encoder.encode("é".repeat(100_000)), new Uint8Array(100_000)]);
  await assert.rejects(readOutsideAgentBody(new Response(source.body), 512 * 1024), OutsideAgentBodyLimitError);
  assert.deepEqual(source.counts, { pulls: 2, cancelled: true });
});

test("declared excess bodies are cancelled before reading any chunks", async () => {
  const source = countedStream([new Uint8Array(100_000)]);
  await assert.rejects(readOutsideAgentBody(new Response(source.body, { headers: { "content-length": "100000" } }), 16_384), OutsideAgentBodyLimitError);
  assert.deepEqual(source.counts, { pulls: 0, cancelled: true });
});
