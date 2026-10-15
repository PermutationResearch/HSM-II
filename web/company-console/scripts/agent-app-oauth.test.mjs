import test from "node:test";
import assert from "node:assert/strict";

process.env.HSM_CONSOLE_URL = "http://127.0.0.1:3847";
process.env.HSM_COMPANY_API_BEARER_TOKEN = "transport-bearer-for-tests";
delete process.env.NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN;

const { NextRequest } = await import("next/server");
const oauth = await import("../app/lib/agent-app-oauth.ts");
const tokenRoute = await import("../app/api/agent-oauth/token/route.ts");
const revokeRoute = await import("../app/api/agent-oauth/revoke/route.ts");
const metadataRoute = await import("../app/.well-known/oauth-authorization-server/route.ts");

const ORIGIN = "https://console.example";
const CLIENT = "https://agent.example/oauth/client.json";
const CHALLENGE = "A".repeat(43);

function mockUpstream(respond) {
  const calls = [];
  const original = globalThis.fetch;
  globalThis.fetch = async (input, init = {}) => {
    const url = input instanceof Request ? input.url : String(input);
    calls.push({ url, init, body: init.body ? JSON.parse(init.body) : undefined });
    return respond(url, init);
  };
  return { calls, restore: () => (globalThis.fetch = original) };
}

function authorizeParams(overrides = {}) {
  return new URLSearchParams({
    response_type: "code",
    client_id: CLIENT,
    redirect_uri: "http://127.0.0.1:33418/callback",
    code_challenge: CHALLENGE,
    code_challenge_method: "S256",
    resource: "https://mcp.example/mcp",
    state: "xyz",
    scope: "company_os:tasks company_os:policy company_os:customers",
    ...overrides,
  });
}

test("RFC 8414 metadata advertises PKCE S256, CIMD, iss responses and the agent-app scopes", async () => {
  const response = await metadataRoute.GET(new NextRequest(`${ORIGIN}/.well-known/oauth-authorization-server`));
  assert.equal(response.status, 200);
  const body = await response.json();
  assert.equal(body.issuer, ORIGIN);
  assert.equal(body.authorization_endpoint, `${ORIGIN}/agent-oauth/authorize`);
  assert.equal(body.token_endpoint, `${ORIGIN}/api/agent-oauth/token`);
  assert.deepEqual(body.code_challenge_methods_supported, ["S256"]);
  assert.equal(body.client_id_metadata_document_supported, true);
  assert.equal(body.authorization_response_iss_parameter_supported, true);
  assert.ok(!("registration_endpoint" in body), "no dynamic client registration");
  assert.equal(response.headers.get("access-control-allow-origin"), "*");
});

test("an authorization request keeps only available scopes and requires PKCE and a resource", () => {
  const parsed = oauth.parseAuthorizeRequest(authorizeParams());
  assert.equal(parsed.ok, true);
  assert.deepEqual(parsed.request.requestedScopes, ["company_os:customers", "company_os:tasks"]);
  assert.equal(parsed.request.state, "xyz");

  const noScope = oauth.parseAuthorizeRequest(authorizeParams({ scope: "" }));
  assert.equal(noScope.request.requestedScopes.length, 7, "no scope parameter offers every agent-app scope");

  const plain = oauth.parseAuthorizeRequest(authorizeParams({ code_challenge_method: "plain" }));
  assert.deepEqual([plain.ok, plain.error, plain.redirectable], [false, "invalid_request", true]);
  const noResource = oauth.parseAuthorizeRequest(authorizeParams({ resource: "" }));
  assert.deepEqual([noResource.ok, noResource.error], [false, "invalid_target"]);
  const onlyUnavailable = oauth.parseAuthorizeRequest(authorizeParams({ scope: "company_os:policy" }));
  assert.deepEqual([onlyUnavailable.ok, onlyUnavailable.error], [false, "invalid_scope"]);
});

test("a bad client_id or redirect_uri is never redirected to", () => {
  for (const overrides of [
    { client_id: "http://agent.example/client.json" },
    { client_id: "https://agent.example" },
    { client_id: "https://agent.example/../x" },
    { redirect_uri: "http://evil.example/cb" },
    { redirect_uri: "https://agent.example/cb#frag" },
  ]) {
    const parsed = oauth.parseAuthorizeRequest(authorizeParams(overrides));
    assert.equal(parsed.ok, false, JSON.stringify(overrides));
    assert.equal(parsed.redirectable, false, JSON.stringify(overrides));
  }
});

test("authorization responses carry iss (RFC 9207) and keep the client's query", () => {
  const url = new URL(
    oauth.authorizationRedirect("https://agent.example/cb?app=1", ORIGIN, { code: "c0de", state: "s" }),
  );
  assert.equal(url.searchParams.get("app"), "1");
  assert.equal(url.searchParams.get("code"), "c0de");
  assert.equal(url.searchParams.get("state"), "s");
  assert.equal(url.searchParams.get("iss"), ORIGIN);
  assert.equal(oauth.isLoopbackRedirect("http://127.0.0.1:1/cb"), true);
  assert.equal(oauth.isLoopbackRedirect("https://agent.example/cb"), false);
});

test("an approve body is refused when any scope is unknown or a field is malformed", () => {
  const valid = {
    company_id: "0b5c2a9e-6f0e-4c7a-9d3b-2f1e8a7c6d5e",
    idempotency_key: "1b5c2a9e-6f0e-4c7a-9d3b-2f1e8a7c6d5e",
    client_id: CLIENT,
    redirect_uri: "http://127.0.0.1:33418/callback",
    resource: "https://mcp.example/mcp",
    scopes: ["company_os:tasks", "company_os:customers"],
    code_challenge: CHALLENGE,
    state: "xyz",
  };
  const parsed = oauth.parseApproveBody(valid);
  assert.deepEqual(parsed.scopes, ["company_os:customers", "company_os:tasks"]);
  assert.equal(parsed.clientId, CLIENT);
  assert.equal(oauth.parseApproveBody({ ...valid, scopes: ["company_os:tasks", "company_os:policy"] }), null);
  assert.equal(oauth.parseApproveBody({ ...valid, scopes: [] }), null);
  assert.equal(oauth.parseApproveBody({ ...valid, company_id: "acme" }), null);
  assert.equal(oauth.parseApproveBody({ ...valid, redirect_uri: "http://evil.example/cb" }), null);
  assert.equal(oauth.parseApproveBody({ ...valid, code_challenge: "short" }), null);
  assert.equal(oauth.parseApproveBody({ ...valid, state: 7 }), null);
});

test("scopes are normalized exactly as the host signs them", () => {
  assert.deepEqual(oauth.normalizeAgentAppScopes([" company_os:tasks", "company_os:memory", "company_os:tasks", "x"]), [
    "company_os:memory",
    "company_os:tasks",
  ]);
});

test("the token endpoint relays a form request to the host with only the transport bearer", async () => {
  const upstream = mockUpstream(() =>
    Response.json({ access_token: "a", token_type: "Bearer", refresh_token: "r" }, { status: 200 }),
  );
  try {
    const response = await tokenRoute.POST(
      new NextRequest(`${ORIGIN}/api/agent-oauth/token`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "authorization_code",
          client_id: CLIENT,
          code: "code-1",
          code_verifier: "v".repeat(43),
          redirect_uri: "http://127.0.0.1:33418/callback",
          resource: "https://mcp.example/mcp",
          client_secret: "ignored",
        }).toString(),
      }),
    );
    assert.equal(response.status, 200);
    assert.equal(response.headers.get("cache-control"), "no-store");
    assert.equal(upstream.calls.length, 1);
    assert.equal(upstream.calls[0].url, "http://127.0.0.1:3847/api/company/agent-app-auth/token");
    assert.deepEqual(upstream.calls[0].body, {
      grant_type: "authorization_code",
      client_id: CLIENT,
      code: "code-1",
      code_verifier: "v".repeat(43),
      redirect_uri: "http://127.0.0.1:33418/callback",
      resource: "https://mcp.example/mcp",
    });
    const headers = new Headers(upstream.calls[0].init.headers);
    assert.equal(headers.get("authorization"), "Bearer transport-bearer-for-tests");
    assert.equal(headers.get("x-hsm-principal-token"), null);
  } finally {
    upstream.restore();
  }
});

test("the token endpoint refuses unsupported grants without calling the host", async () => {
  const upstream = mockUpstream(() => Response.json({}));
  try {
    const response = await tokenRoute.POST(
      new NextRequest(`${ORIGIN}/api/agent-oauth/token`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ grant_type: "client_credentials", client_id: CLIENT }).toString(),
      }),
    );
    assert.equal(response.status, 400);
    assert.equal((await response.json()).error, "unsupported_grant_type");
    assert.equal(upstream.calls.length, 0);
  } finally {
    upstream.restore();
  }
});

test("revocation answers 200 and forwards token and client_id", async () => {
  const upstream = mockUpstream(() => Response.json({}));
  try {
    const response = await revokeRoute.POST(
      new NextRequest(`${ORIGIN}/api/agent-oauth/revoke`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ token: "hsmar_x", client_id: CLIENT }).toString(),
      }),
    );
    assert.equal(response.status, 200);
    assert.deepEqual(upstream.calls[0].body, { token: "hsmar_x", client_id: CLIENT });
  } finally {
    upstream.restore();
  }
});
