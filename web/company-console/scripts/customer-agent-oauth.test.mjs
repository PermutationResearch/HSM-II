import test from "node:test";
import assert from "node:assert/strict";

process.env.HSM_CONSOLE_URL = "http://127.0.0.1:3847";
process.env.HSM_COMPANY_API_BEARER_TOKEN = "transport-bearer-for-tests";
delete process.env.NEXT_PUBLIC_COMPANY_CONSOLE_ORIGIN;

const { NextRequest } = await import("next/server");
const oauth = await import("../app/lib/customer-agent-oauth.ts");
const requestsRoute = await import("../app/api/customer-agent/[companyId]/v1/requests/route.ts");
const tokenRoute = await import("../app/api/oauth/[companyId]/token/route.ts");
const authorizeRoute = await import("../app/api/oauth/[companyId]/authorize/route.ts");
const asMetadata = await import("../app/.well-known/oauth-authorization-server/oauth/[companyId]/route.ts");

const COMPANY = "0b5c2a9e-6f0e-4c7a-9d3b-2f1e8a7c6d5e";
const ORIGIN = "https://console.example";
const INVITE = `hsmci_${"a".repeat(64)}`;
const context = { params: Promise.resolve({ companyId: COMPANY }) };

/** Replace global fetch for one test; record what reached the host. */
function mockUpstream(respond) {
  const calls = [];
  const original = globalThis.fetch;
  globalThis.fetch = async (input, init = {}) => {
    const url = input instanceof Request ? input.url : String(input);
    const headers = new Headers(init.headers);
    calls.push({ url, headers, body: init.body ? JSON.parse(init.body) : undefined });
    return respond(url, headers);
  };
  return { calls, restore: () => { globalThis.fetch = original; } };
}

test("issuer metadata points at per-company PKCE-only endpoints", () => {
  const metadata = oauth.authorizationServerMetadata(ORIGIN, COMPANY);
  assert.equal(metadata.issuer, `${ORIGIN}/oauth/${COMPANY}`);
  assert.equal(metadata.token_endpoint, `${ORIGIN}/api/oauth/${COMPANY}/token`);
  assert.deepEqual(metadata.code_challenge_methods_supported, ["S256"]);
  assert.deepEqual(metadata.token_endpoint_auth_methods_supported, ["none"]);
  const resource = oauth.protectedResourceMetadata(ORIGIN, COMPANY);
  assert.deepEqual(resource.authorization_servers, [metadata.issuer]);
  assert.equal(resource.resource, `${ORIGIN}/api/customer-agent/${COMPANY}`);
});

test("configured public origin wins over the request host", () => {
  assert.equal(oauth.issuerOrigin("http://attacker.example", "https://console.example/"), ORIGIN);
  assert.equal(oauth.issuerOrigin("http://127.0.0.1:3050/", ""), "http://127.0.0.1:3050");
});

test("authorization requests without S256 PKCE or response_type=code are refused", () => {
  const base = { client_id: "pa_x", redirect_uri: "https://agent.example/cb", response_type: "code" };
  assert.equal(oauth.authorizeRequestFromSearch(new URLSearchParams(base)).ok, false);
  const plain = { ...base, code_challenge: "x".repeat(43), code_challenge_method: "plain" };
  assert.equal(oauth.authorizeRequestFromSearch(new URLSearchParams(plain)).ok, false);
  const token = { ...base, response_type: "token", code_challenge: "x".repeat(43), code_challenge_method: "S256" };
  assert.equal(oauth.authorizeRequestFromSearch(new URLSearchParams(token)).ok, false);
  const good = oauth.authorizeRequestFromSearch(
    new URLSearchParams({ ...base, code_challenge: "x".repeat(43), code_challenge_method: "S256", state: "s1" }),
  );
  assert.equal(good.ok, true);
  assert.equal(good.value.scope, "customer:requests.read");
});

test("invite codes are read only from a well-formed fragment", () => {
  assert.equal(oauth.inviteCodeFromFragment(`#code=${INVITE}`), INVITE);
  assert.equal(oauth.inviteCodeFromFragment("#code=hsmp_not_an_invite"), null);
  assert.equal(
    oauth.inviteLink(ORIGIN, COMPANY, INVITE),
    `${ORIGIN}/oauth/${COMPANY}/invite#code=${INVITE}`,
  );
});

test("discovery route rejects a non-UUID company", async () => {
  const response = await asMetadata.GET(
    new NextRequest(`${ORIGIN}/.well-known/oauth-authorization-server/oauth/nope`),
    { params: Promise.resolve({ companyId: "nope" }) },
  );
  assert.equal(response.status, 404);
});

test("resource route challenges agents toward the RFC 9728 metadata", async () => {
  const upstream = mockUpstream(() => Response.json({ error: "invalid_token" }, { status: 401 }));
  try {
    const missing = await requestsRoute.GET(new NextRequest(`${ORIGIN}/api/customer-agent/${COMPANY}/v1/requests`), context);
    assert.equal(missing.status, 401);
    assert.match(missing.headers.get("www-authenticate"), /resource_metadata="https:\/\/console\.example\/\.well-known\/oauth-protected-resource\/api\/customer-agent\//);
    assert.equal(upstream.calls.length, 0, "no bearer means no host call");

    const rejected = await requestsRoute.GET(
      new NextRequest(`${ORIGIN}/api/customer-agent/${COMPANY}/v1/requests`, {
        headers: { authorization: "Bearer hsmca_agent_token" },
      }),
      context,
    );
    assert.equal(rejected.status, 401);
    assert.match(rejected.headers.get("www-authenticate"), /error="invalid_token"/);
  } finally {
    upstream.restore();
  }
});

test("the agent token reaches the host only in the customer-agent header", async () => {
  const upstream = mockUpstream(() => Response.json({ requests: [] }));
  try {
    const response = await requestsRoute.GET(
      new NextRequest(`${ORIGIN}/api/customer-agent/${COMPANY}/v1/requests`, {
        headers: { authorization: "Bearer hsmca_agent_token", "x-hsm-principal-token": "hsmp_forged" },
      }),
      context,
    );
    assert.equal(response.status, 200);
    const [call] = upstream.calls;
    assert.equal(call.url, `http://127.0.0.1:3847/api/company/companies/${COMPANY}/customer-agent/v1/requests`);
    assert.equal(call.headers.get("x-hsm-customer-agent-token"), "hsmca_agent_token");
    assert.equal(call.headers.get("authorization"), "Bearer transport-bearer-for-tests");
    assert.equal(call.headers.get("x-hsm-principal-token"), null);
  } finally {
    upstream.restore();
  }
});

test("token endpoint accepts the standard form encoding and forwards camelCase", async () => {
  const upstream = mockUpstream(() => Response.json({ access_token: "hsmca_x", token_type: "Bearer" }));
  try {
    const form = new URLSearchParams({
      grant_type: "authorization_code",
      client_id: "pa_client",
      code: "hsmcc_code",
      code_verifier: "v".repeat(43),
      redirect_uri: "https://agent.example/cb",
    });
    const response = await tokenRoute.POST(
      new NextRequest(`${ORIGIN}/api/oauth/${COMPANY}/token`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: form.toString(),
      }),
      context,
    );
    assert.equal(response.status, 200);
    assert.equal(response.headers.get("cache-control"), "no-store");
    assert.deepEqual(upstream.calls[0].body, {
      grantType: "authorization_code",
      clientId: "pa_client",
      code: "hsmcc_code",
      codeVerifier: "v".repeat(43),
      redirectUri: "https://agent.example/cb",
    });

    const unsupported = await tokenRoute.POST(
      new NextRequest(`${ORIGIN}/api/oauth/${COMPANY}/token`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: "grant_type=password&client_id=pa_client",
      }),
      context,
    );
    assert.equal(unsupported.status, 400);
    assert.equal((await unsupported.json()).error, "unsupported_grant_type");
    assert.equal(upstream.calls.length, 1, "refused grants never reach the host");
  } finally {
    upstream.restore();
  }
});

test("consent approval is same-origin only and redeems the invite cookie once", async () => {
  const upstream = mockUpstream(() => Response.json({ ok: true, redirectTo: "https://agent.example/cb?code=c" }));
  const body = JSON.stringify({
    clientId: "pa_client",
    redirectUri: "https://agent.example/cb",
    codeChallenge: "x".repeat(43),
    codeChallengeMethod: "S256",
  });
  const cookie = `${oauth.inviteCookieName(COMPANY)}=${INVITE}`;
  try {
    const crossSite = await authorizeRoute.POST(
      new NextRequest(`${ORIGIN}/api/oauth/${COMPANY}/authorize`, {
        method: "POST",
        headers: { origin: "https://evil.example", "x-forwarded-host": "console.example", cookie, "content-type": "application/json" },
        body,
      }),
      context,
    );
    assert.equal(crossSite.status, 403);
    assert.equal(upstream.calls.length, 0);

    const approved = await authorizeRoute.POST(
      new NextRequest(`${ORIGIN}/api/oauth/${COMPANY}/authorize`, {
        method: "POST",
        headers: { origin: ORIGIN, "x-forwarded-host": "console.example", cookie, "content-type": "application/json" },
        body,
      }),
      context,
    );
    assert.equal(approved.status, 200);
    assert.equal(upstream.calls[0].body.inviteCode, INVITE);
    assert.match(approved.headers.get("set-cookie"), /Max-Age=0/);
  } finally {
    upstream.restore();
  }
});
