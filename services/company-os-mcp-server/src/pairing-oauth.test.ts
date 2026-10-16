import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  startCompanyOsRemoteMcpHttpServer,
  type CompanyOsRemoteMcpHttpServer,
} from "./http-mcp-server.js";
import { resolveCompanyOsRemoteMcpConfig, type CompanyOsRemoteMcpConfig } from "./remote-mcp-config.js";

const OPERATOR = "operator-secret-token";
const REDIRECT = "https://grok.example/connectors/oauth/callback";

function config(stateFile: string, overrides: Partial<CompanyOsRemoteMcpConfig> = {}): CompanyOsRemoteMcpConfig {
  return {
    apiBase: "http://company-os.test",
    apiBearerToken: "api-secret",
    companyId: "company-1",
    principalToken: "grok-principal-secret",
    principalCompanyId: "company-1",
    actor: "grok-remote",
    approvalMode: "bound",
    inboundToken: OPERATOR,
    host: "127.0.0.1",
    port: 0,
    path: "/mcp",
    maxBodyBytes: 256 * 1024,
    maxRequestsPerMinute: 1_000,
    maxSessions: 8,
    sessionIdleTtlMs: 60_000,
    maxRateLimitKeys: 8,
    toolScope: new Set(["company_os_get_company"]),
    allowMutations: false,
    allowedHosts: [],
    allowedOrigins: [],
    pairingOAuth: {
      issuer: "https://mcp.example",
      resource: "https://mcp.example/mcp",
      path: "/mcp",
      stateFile,
    },
    ...overrides,
  };
}

type Running = { server: CompanyOsRemoteMcpHttpServer; base: string };

async function start(remoteConfig: CompanyOsRemoteMcpConfig): Promise<Running> {
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    loadAuthFiles: false,
    recordRefusal: () => {},
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("no port");
  return { server, base: `http://127.0.0.1:${address.port}` };
}

function stateDir(): { file: string; cleanup: () => void } {
  const dir = mkdtempSync(join(tmpdir(), "pairing-oauth-"));
  return { file: join(dir, "pairing.json"), cleanup: () => rmSync(dir, { recursive: true, force: true }) };
}

function pkce(): { verifier: string; challenge: string } {
  const verifier = randomBytes(32).toString("base64url");
  return { verifier, challenge: createHash("sha256").update(verifier).digest("base64url") };
}

function initialize(token?: string): RequestInit {
  return {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
      ...(token ? { authorization: `Bearer ${token}` } : {}),
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "t", version: "1" } },
    }),
  };
}

async function register(base: string, redirectUris = [REDIRECT]): Promise<string> {
  const response = await fetch(`${base}/oauth/register`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ client_name: "Grok", redirect_uris: redirectUris, token_endpoint_auth_method: "none" }),
  });
  assert.equal(response.status, 201, "registration succeeds");
  const body = (await response.json()) as { client_id: string; redirect_uris: string[]; token_endpoint_auth_method: string };
  assert.deepEqual(body.redirect_uris, redirectUris);
  assert.equal(body.token_endpoint_auth_method, "none");
  return body.client_id;
}

async function pairingCode(base: string): Promise<string> {
  const response = await fetch(`${base}/oauth/pairing-codes`, {
    method: "POST",
    headers: { authorization: `Bearer ${OPERATOR}` },
  });
  assert.equal(response.status, 201, "operator can mint a pairing code");
  return ((await response.json()) as { code: string }).code;
}

function authorizeParams(clientId: string, challenge: string, extra: Record<string, string> = {}): URLSearchParams {
  return new URLSearchParams({
    response_type: "code",
    client_id: clientId,
    redirect_uri: REDIRECT,
    code_challenge: challenge,
    code_challenge_method: "S256",
    state: "state-123",
    resource: "https://mcp.example/mcp",
    ...extra,
  });
}

async function approve(base: string, params: URLSearchParams, code: string): Promise<Response> {
  const form = new URLSearchParams(params);
  form.set("pairing_code", code);
  return fetch(`${base}/oauth/authorize`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: form,
    redirect: "manual",
  });
}

async function tokenRequest(base: string, fields: Record<string, string>): Promise<Response> {
  return fetch(`${base}/oauth/token`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams(fields),
  });
}

type Tokens = { access_token: string; refresh_token: string; token_type: string; expires_in: number };

/** Register, approve with a fresh pairing code, and exchange the code. */
async function connect(base: string): Promise<{ clientId: string; tokens: Tokens }> {
  const clientId = await register(base);
  const { verifier, challenge } = pkce();
  const approved = await approve(base, authorizeParams(clientId, challenge), await pairingCode(base));
  assert.equal(approved.status, 303);
  const location = new URL(approved.headers.get("location") ?? "");
  const exchanged = await tokenRequest(base, {
    grant_type: "authorization_code",
    code: location.searchParams.get("code") ?? "",
    code_verifier: verifier,
    client_id: clientId,
    redirect_uri: REDIRECT,
    resource: "https://mcp.example/mcp",
  });
  assert.equal(exchanged.status, 200, "authorization code exchanges for tokens");
  return { clientId, tokens: (await exchanged.json()) as Tokens };
}

test("discovery names this bridge as its own authorization server with dynamic registration and S256", async () => {
  const state = stateDir();
  const { server, base } = await start(config(state.file));
  try {
    const resource = await fetch(`${base}/.well-known/oauth-protected-resource/mcp`);
    assert.equal(resource.status, 200);
    const resourceBody = (await resource.json()) as Record<string, unknown>;
    assert.equal(resourceBody.resource, "https://mcp.example/mcp");
    assert.deepEqual(resourceBody.authorization_servers, ["https://mcp.example"]);

    const metadata = (await (await fetch(`${base}/.well-known/oauth-authorization-server`)).json()) as Record<string, unknown>;
    assert.equal(metadata.issuer, "https://mcp.example");
    assert.equal(metadata.registration_endpoint, "https://mcp.example/oauth/register");
    assert.equal(metadata.authorization_endpoint, "https://mcp.example/oauth/authorize");
    assert.equal(metadata.token_endpoint, "https://mcp.example/oauth/token");
    assert.deepEqual(metadata.code_challenge_methods_supported, ["S256"]);
    assert.deepEqual(metadata.token_endpoint_auth_methods_supported, ["none"]);

    const anonymous = await fetch(`${base}/mcp`, initialize());
    assert.equal(anonymous.status, 401);
    assert.equal(
      anonymous.headers.get("www-authenticate"),
      'Bearer resource_metadata="https://mcp.example/.well-known/oauth-protected-resource/mcp"',
    );
  } finally {
    await server.close();
    state.cleanup();
  }
});

test("a pairing code from the operator connects a registered client and its token opens an MCP session", async () => {
  const state = stateDir();
  const { server, base } = await start(config(state.file));
  try {
    const clientId = await register(base);
    const { verifier, challenge } = pkce();
    const params = authorizeParams(clientId, challenge);

    const page = await fetch(`${base}/oauth/authorize?${params}`);
    assert.equal(page.status, 200);
    const html = await page.text();
    assert.match(html, /Grok/, "the page names the client");
    assert.match(html, /grok\.example/, "the page shows where the agent returns");
    assert.equal(page.headers.get("x-frame-options"), "DENY");
    assert.doesNotMatch(
      page.headers.get("content-security-policy") ?? "",
      /form-action/,
      "the approval redirect may hand off to the client's app (Cursor sends https then cursor://), so form-action must not cut the chain",
    );

    const wrong = await approve(base, params, "AAAA-AAAA");
    assert.equal(wrong.status, 400, "a wrong pairing code does not redirect");
    assert.equal(wrong.headers.get("location"), null);

    const approved = await approve(base, params, await pairingCode(base));
    assert.equal(approved.status, 303);
    const location = new URL(approved.headers.get("location") ?? "");
    assert.equal(`${location.origin}${location.pathname}`, REDIRECT);
    assert.equal(location.searchParams.get("state"), "state-123");
    assert.equal(location.searchParams.get("iss"), "https://mcp.example");
    const code = location.searchParams.get("code") ?? "";

    const badVerifier = await tokenRequest(base, {
      grant_type: "authorization_code",
      code,
      code_verifier: pkce().verifier,
      client_id: clientId,
      redirect_uri: REDIRECT,
    });
    assert.equal(badVerifier.status, 400, "PKCE verifier must match");

    const exchanged = await tokenRequest(base, {
      grant_type: "authorization_code",
      code,
      code_verifier: verifier,
      client_id: clientId,
      redirect_uri: REDIRECT,
    });
    assert.equal(exchanged.status, 400, "a code is single use, even after a failed attempt");

    const { tokens } = await connect(base);
    assert.equal(tokens.token_type, "Bearer");
    assert.ok(tokens.expires_in > 0);
    const opened = await fetch(`${base}/mcp`, initialize(tokens.access_token));
    assert.equal(opened.status, 200, "the access token opens an MCP session");
    assert.ok(opened.headers.get("mcp-session-id"));
  } finally {
    await server.close();
    state.cleanup();
  }
});

test("pairing codes need the operator token, are single use, and lock out after repeated guesses", async () => {
  const state = stateDir();
  const { server, base } = await start(config(state.file));
  try {
    const anonymous = await fetch(`${base}/oauth/pairing-codes`, { method: "POST" });
    assert.equal(anonymous.status, 401);

    const clientId = await register(base);
    const code = await pairingCode(base);
    assert.equal((await approve(base, authorizeParams(clientId, pkce().challenge), code)).status, 303);
    assert.equal(
      (await approve(base, authorizeParams(clientId, pkce().challenge), code)).status,
      400,
      "a used pairing code is refused",
    );

    const live = await pairingCode(base);
    for (let attempt = 0; attempt < 10; attempt += 1) {
      await approve(base, authorizeParams(clientId, pkce().challenge), `ZZZZ-${String(attempt).padStart(4, "0")}`);
    }
    assert.equal(
      (await approve(base, authorizeParams(clientId, pkce().challenge), live)).status,
      400,
      "after ten wrong guesses every outstanding pairing code is void",
    );
  } finally {
    await server.close();
    state.cleanup();
  }
});

test("a tampered client id or an unregistered redirect is refused without redirecting", async () => {
  const state = stateDir();
  const { server, base } = await start(config(state.file));
  try {
    const clientId = await register(base);
    const [prefix, payload] = clientId.split(".");
    const forgedPayload = Buffer.from(
      JSON.stringify({ ...JSON.parse(Buffer.from(payload, "base64url").toString()), r: ["https://evil.example/cb"] }),
    ).toString("base64url");
    const forged = `${prefix}.${forgedPayload}.${clientId.split(".")[2]}`;
    const forgedPage = await fetch(
      `${base}/oauth/authorize?${authorizeParams(forged, pkce().challenge, { redirect_uri: "https://evil.example/cb" })}`,
      { redirect: "manual" },
    );
    assert.equal(forgedPage.status, 400);
    assert.equal(forgedPage.headers.get("location"), null);

    const unregistered = await approve(
      base,
      authorizeParams(clientId, pkce().challenge, { redirect_uri: "https://evil.example/cb" }),
      await pairingCode(base),
    );
    assert.equal(unregistered.status, 400);
    assert.equal(unregistered.headers.get("location"), null);

    const insecure = await fetch(`${base}/oauth/register`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ client_name: "x", redirect_uris: ["http://evil.example/cb"] }),
    });
    assert.equal(insecure.status, 400, "a non-loopback http redirect cannot be registered");
  } finally {
    await server.close();
    state.cleanup();
  }
});

test("refresh tokens rotate, and replaying an old one revokes the connection", async () => {
  const state = stateDir();
  const { server, base } = await start(config(state.file));
  try {
    const { clientId, tokens } = await connect(base);
    const rotated = await tokenRequest(base, {
      grant_type: "refresh_token",
      refresh_token: tokens.refresh_token,
      client_id: clientId,
    });
    assert.equal(rotated.status, 200);
    const next = (await rotated.json()) as Tokens;
    assert.notEqual(next.refresh_token, tokens.refresh_token);
    assert.equal((await fetch(`${base}/mcp`, initialize(next.access_token))).status, 200);

    const replay = await tokenRequest(base, {
      grant_type: "refresh_token",
      refresh_token: tokens.refresh_token,
      client_id: clientId,
    });
    assert.equal(replay.status, 400);
    assert.equal(
      (await fetch(`${base}/mcp`, initialize(next.access_token))).status,
      401,
      "a replayed refresh token ends the whole connection",
    );
  } finally {
    await server.close();
    state.cleanup();
  }
});

test("connections survive a bridge restart in a private state file, and the operator can revoke them all", async () => {
  const state = stateDir();
  const first = await start(config(state.file));
  let tokens: Tokens;
  try {
    tokens = (await connect(first.base)).tokens;
  } finally {
    await first.server.close();
  }
  assert.equal(statSync(state.file).mode & 0o777, 0o600, "the state file is private");

  const second = await start(config(state.file));
  try {
    assert.equal((await fetch(`${second.base}/mcp`, initialize(tokens.access_token))).status, 200);
    const listed = await fetch(`${second.base}/oauth/grants`, { headers: { authorization: `Bearer ${OPERATOR}` } });
    const grants = (await listed.json()) as { grants: Array<{ client_name: string; redirect_host: string }> };
    assert.equal(grants.grants.length, 1);
    assert.equal(grants.grants[0].client_name, "Grok");
    assert.equal(grants.grants[0].redirect_host, "grok.example");
    assert.doesNotMatch(JSON.stringify(grants), /access|refresh|hash/i, "the listing carries no secrets");

    const revoked = await fetch(`${second.base}/oauth/grants`, {
      method: "DELETE",
      headers: { authorization: `Bearer ${OPERATOR}` },
    });
    assert.equal(revoked.status, 200);
    assert.equal((await fetch(`${second.base}/mcp`, initialize(tokens.access_token))).status, 401);
  } finally {
    await second.server.close();
    state.cleanup();
  }
});

test("pairing sign-in is configured from the environment and needs a public URL and the operator token", () => {
  const base = {
    HSM_COMPANY_ID: "00000000-0000-4000-8000-000000000001",
    HSM_COMPANY_PRINCIPAL_TOKEN: "principal",
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: OPERATOR,
    HSM_COMPANY_OS_REMOTE_MCP_PAIRING_STATE_FILE: "/tmp/pairing.json",
  };
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(base), /HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL/);
  const resolved = resolveCompanyOsRemoteMcpConfig({
    ...base,
    HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
  });
  assert.deepEqual(resolved.pairingOAuth, {
    issuer: "https://mcp.example",
    resource: "https://mcp.example/mcp",
    path: "/mcp",
    stateFile: "/tmp/pairing.json",
  });
  assert.throws(
    () =>
      resolveCompanyOsRemoteMcpConfig({
        ...base,
        HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
        HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER: "https://console.example",
      }),
    /pairing/i,
    "pairing and Company OS agent-app sign-in are exclusive",
  );
});
