import assert from "node:assert/strict";
import test from "node:test";

import { createLocalJWKSet, exportJWK, generateKeyPair, SignJWT } from "jose";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";

import { CompanyOsMcpClient } from "./client.js";
import { createCompanyOsMcpServer } from "./mcp-server.js";
import {
  createCompanyOsRemoteMcpHttpServer,
  startCompanyOsRemoteMcpHttpServer,
  type CompanyOsRemoteMcpHttpServer,
} from "./http-mcp-server.js";
import {
  COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS,
  DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
  type CompanyOsRemoteMcpConfig,
} from "./remote-mcp-config.js";

test("OAuth remote MCP validates audience, tenant, scopes, and session principal while publishing discovery and CIMD", async () => {
  const { publicKey, privateKey } = await generateKeyPair("RS256");
  const publicJwk = { ...await exportJWK(publicKey), kid: "mcp-test-key", alg: "RS256", use: "sig" };
  const remoteConfig = config(["company_os_health", "company_os_create_task"]);
  remoteConfig.allowMutations = true;
  remoteConfig.inboundToken = undefined;
  remoteConfig.oauth = {
    issuer: "https://auth.example.test",
    jwksUri: "https://auth.example.test/jwks.json",
    resource: "https://mcp.example.test/mcp",
    zeronRedirectUri: "http://127.0.0.1:3851/oauth/callback",
  };
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    createRuntime: runtimeFactory(remoteConfig, []),
    loadAuthFiles: false,
    recordRefusal: () => {},
    oauthKeyResolver: createLocalJWKSet({ keys: [publicJwk] }),
  });
  const token = (claims: Record<string, unknown> = {}, subject = "operator-1") =>
    new SignJWT({ client_id: "https://mcp.example.test/oauth/zeron-company-os.json",
      company_id: "company-1", scope: "company_os:mcp:read", ...claims })
      .setProtectedHeader({ alg: "RS256", kid: "mcp-test-key" })
      .setIssuer("https://auth.example.test")
      .setAudience("https://mcp.example.test/mcp")
      .setSubject(subject)
      .setExpirationTime("5m")
      .sign(privateKey);
  try {
    const endpoint = await listeningAddress(server);
    const metadata = await fetch(new URL("/.well-known/oauth-protected-resource/mcp", endpoint));
    assert.equal(metadata.status, 200);
    assert.deepEqual(await metadata.json(), {
      resource: remoteConfig.oauth.resource,
      authorization_servers: [remoteConfig.oauth.issuer],
      bearer_methods_supported: ["header"],
      scopes_supported: ["company_os:mcp:read", "company_os:mcp:write"],
    });
    const cimd = await fetch(new URL("/oauth/zeron-company-os.json", endpoint));
    assert.equal(cimd.status, 200);
    assert.deepEqual(await cimd.json(), {
      client_id: "https://mcp.example.test/oauth/zeron-company-os.json",
      client_name: "Zeron Company OS Desktop",
      client_uri: "https://mcp.example.test",
      redirect_uris: [remoteConfig.oauth.zeronRedirectUri],
      grant_types: ["authorization_code"],
      response_types: ["code"],
      token_endpoint_auth_method: "none",
    });
    const unauthorized = await fetch(endpoint, { method: "POST" });
    assert.equal(unauthorized.status, 401);
    assert.match(unauthorized.headers.get("www-authenticate") ?? "", /resource_metadata="https:\/\/mcp\.example\.test/);
    for (const invalid of [
      await token({ company_id: "company-2" }),
      await token({ scope: "company_os:mcp:write" }),
      await new SignJWT({ client_id: "client", company_id: "company-1", scope: "company_os:mcp:read" })
        .setProtectedHeader({ alg: "RS256", kid: "mcp-test-key" })
        .setIssuer("https://auth.example.test")
        .setAudience("https://other.example.test/mcp")
        .setSubject("operator-1").setExpirationTime("5m").sign(privateKey),
    ]) {
      assert.equal((await fetch(endpoint, { method: "POST", headers: { Authorization: `Bearer ${invalid}` } })).status, 401);
    }
    const valid = await token();
    const init = await fetch(endpoint, {
      method: "POST",
      headers: { Authorization: `Bearer ${valid}`, "content-type": "application/json",
        accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize",
        params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "test", version: "1" } } }),
    });
    assert.equal(init.status, 200);
    const sessionId = init.headers.get("mcp-session-id");
    assert.ok(sessionId);
    const otherSubject = await token({}, "operator-2");
    const stolenSession = await fetch(endpoint, {
      method: "POST",
      headers: { Authorization: `Bearer ${otherSubject}`, "mcp-session-id": sessionId,
        "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/list" }),
    });
    assert.equal(stolenSession.status, 403);
    const otherClient = await token({ client_id: "https://other.example.test/client.json" });
    const crossClient = await fetch(endpoint, {
      method: "POST",
      headers: { Authorization: `Bearer ${otherClient}`, "mcp-session-id": sessionId,
        "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 4, method: "tools/list" }),
    });
    assert.equal(crossClient.status, 403);
    const mutation = await fetch(endpoint, {
      method: "POST",
      headers: { Authorization: `Bearer ${valid}`, "mcp-session-id": sessionId,
        "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 5, method: "tools/call",
        params: { name: "company_os_create_task", arguments: { company_id: "company-1" } } }),
    });
    assert.equal(mutation.status, 403);
    assert.match(mutation.headers.get("www-authenticate") ?? "", /insufficient_scope/);
    const rotatedToken = await token({ jti: "rotated-token" });
    const sameSubject = await fetch(endpoint, {
      method: "POST",
      headers: { Authorization: `Bearer ${rotatedToken}`, "mcp-session-id": sessionId,
        "content-type": "application/json", accept: "application/json, text/event-stream" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 3, method: "tools/list" }),
    });
    assert.equal(sameSubject.status, 200);
  } finally {
    await server.close();
  }
});

function config(scope: string[]): CompanyOsRemoteMcpConfig {
  return {
    apiBase: "http://company-os.test",
    apiBearerToken: "api-secret",
    companyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    actor: "grok-bridge-test",
    approvalMode: "strict",
    inboundToken: "grok-secret",
    host: "127.0.0.1",
    port: 0,
    path: "/mcp",
    maxBodyBytes: 256 * 1024,
    maxRequestsPerMinute: 100,
    maxSessions: 4,
    sessionIdleTtlMs: 60_000,
    maxRateLimitKeys: 8,
    toolScope: new Set(scope),
    allowMutations: false,
    allowedHosts: [],
    allowedOrigins: [],
  };
}

function runtimeFactory(
  remoteConfig: CompanyOsRemoteMcpConfig,
  requests: Array<{ url: string; init: RequestInit }>,
) {
  return () => {
    const client = new CompanyOsMcpClient({
      apiBase: remoteConfig.apiBase,
      bearerToken: remoteConfig.apiBearerToken,
      principalToken: remoteConfig.principalToken,
      principalCompanyId: remoteConfig.principalCompanyId,
      defaultCompanyId: remoteConfig.companyId,
      actor: remoteConfig.actor,
      approvalMode: remoteConfig.approvalMode,
      fetchImpl: async (input, init = {}) => {
        requests.push({ url: String(input), init });
        return new Response(JSON.stringify({ company: { id: remoteConfig.companyId } }), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      },
    });
    return createCompanyOsMcpServer({
      client,
      toolScope: remoteConfig.toolScope,
      loadAuthFiles: false,
      protocol: "mcp_streamable_http",
      reloadAuth: () => {},
    });
  };
}

async function listeningAddress(server: CompanyOsRemoteMcpHttpServer): Promise<string> {
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("HTTP test server did not expose a port");
  return `http://127.0.0.1:${address.port}/mcp`;
}

test("remote HTTP MCP authenticates, initializes, advertises the safe scope, and proxies server-held credentials", async () => {
  const requests: Array<{ url: string; init: RequestInit }> = [];
  const remoteConfig = config(["company_os_health", "company_os_get_company"]);
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    createRuntime: runtimeFactory(remoteConfig, requests),
    loadAuthFiles: false,
    recordRefusal: () => {},
  });

  try {
    const endpoint = await listeningAddress(server);
    const unauthorized = await fetch(endpoint, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: {} }),
    });
    assert.equal(unauthorized.status, 401);

    const transport = new StreamableHTTPClientTransport(new URL(endpoint), {
      requestInit: { headers: { Authorization: "Bearer grok-secret" } },
      reconnectionOptions: {
        maxReconnectionDelay: 50,
        initialReconnectionDelay: 10,
        reconnectionDelayGrowFactor: 1,
        maxRetries: 0,
      },
    });
    const mcpClient = new Client({ name: "grok-remote-test", version: "1.0.0" });

    try {
      await mcpClient.connect(transport);
      const listed = await mcpClient.listTools();
      assert.deepEqual(
        listed.tools.map((tool) => tool.name).sort(),
        ["company_os_get_company", "company_os_health"],
      );

      const result = await mcpClient.callTool({
        name: "company_os_get_company",
        arguments: { company_id: "company-1" },
      });
      assert.equal(result.isError, undefined);
      assert.equal((result.structuredContent as { schema?: string }).schema, "hsm.company_os.result.v1");
      assert.deepEqual((result.structuredContent as { data?: unknown }).data, {
        company: { id: "company-1" },
      });
      assert.equal(requests.length, 2, "the tool call and readiness observation should both reach Company OS");
      assert.match(requests[0]?.url ?? "", /\/api\/company\/companies\/company-1$/);
      const headers = new Headers(requests[0]?.init.headers);
      assert.equal(headers.get("authorization"), "Bearer api-secret");
      assert.equal(headers.get("x-hsm-principal-token"), "principal-secret");
      assert.equal(headers.get("x-hsm-principal-company-id"), "company-1");
      assert.notEqual(headers.get("authorization"), "Bearer grok-secret");
    } finally {
      await mcpClient.close();
    }
  } finally {
    await server.close();
  }
});

test("remote HTTP MCP rejects cross-company arguments at the admission boundary", async () => {
  const remoteConfig = config(["company_os_get_company"]);
  const refusals: Array<{ companyId: string; requestId: string; code: string; status: number; toolName?: string }> = [];
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    createRuntime: runtimeFactory(remoteConfig, []),
    loadAuthFiles: false,
    recordRefusal: (observation) => {
      refusals.push(observation);
    },
  });

  try {
    const endpoint = await listeningAddress(server);
    const initResponse = await fetch(endpoint, {
      method: "POST",
      headers: {
        Authorization: "Bearer grok-secret",
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "test", version: "1" } },
      }),
    });
    assert.equal(initResponse.status, 200);
    const sessionId = initResponse.headers.get("mcp-session-id");
    assert.ok(sessionId);

    const crossCompany = await fetch(endpoint, {
      method: "POST",
      headers: {
        Authorization: "Bearer grok-secret",
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        "mcp-session-id": sessionId,
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: { name: "company_os_get_company", arguments: { company_id: "company-2" } },
      }),
    });
    assert.equal(crossCompany.status, 403);
    assert.deepEqual(refusals, [
      {
        companyId: "company-1",
        requestId: refusals[0]?.requestId,
        code: "remote_mcp_cross_company",
        status: 403,
        toolName: "company_os_get_company",
      },
    ]);
    assert.equal(server.sessions.size, 1);
  } finally {
    await server.close();
  }
});

test("remote HTTP MCP rejects an unknown session and oversized body", async () => {
  const remoteConfig = config(["company_os_health"]);
  remoteConfig.maxBodyBytes = 16_384;
  const server = createCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    createRuntime: runtimeFactory(remoteConfig, []),
    loadAuthFiles: false,
    recordRefusal: () => {},
  });
  await new Promise<void>((resolve, reject) => {
    server.httpServer.listen(0, "127.0.0.1", (error?: Error) => (error ? reject(error) : resolve()));
  });

  try {
    const endpoint = await listeningAddress(server);
    const unknownSession = await fetch(endpoint, {
      method: "GET",
      headers: { Authorization: "Bearer grok-secret", "mcp-session-id": "missing-session" },
    });
    assert.equal(unknownSession.status, 404);

    const oversized = await fetch(endpoint, {
      method: "POST",
      headers: {
        Authorization: "Bearer grok-secret",
        "content-type": "application/json",
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", padding: "x".repeat(20_000) }),
    });
    assert.equal(oversized.status, 413);
  } finally {
    await server.close();
  }
});

test("remote HTTP MCP keeps initialized sessions within the configured cap", async () => {
  const remoteConfig = config(["company_os_health"]);
  remoteConfig.maxSessions = 1;
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    createRuntime: runtimeFactory(remoteConfig, []),
    loadAuthFiles: false,
    recordRefusal: () => {},
  });

  try {
    const endpoint = await listeningAddress(server);
    const initializeBody = JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-03-26", capabilities: {}, clientInfo: { name: "cap-test", version: "1" } },
    });
    const first = await fetch(endpoint, {
      method: "POST",
      headers: {
        Authorization: "Bearer grok-secret",
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
      },
      body: initializeBody,
    });
    assert.equal(first.status, 200);
    assert.ok(first.headers.get("mcp-session-id"));
    assert.equal(server.sessions.size, 1);

    const second = await fetch(endpoint, {
      method: "POST",
      headers: {
        Authorization: "Bearer grok-secret",
        "content-type": "application/json",
      },
      body: initializeBody,
    });
    assert.equal(second.status, 503);
    assert.equal(server.sessions.size, 1);
  } finally {
    await server.close();
  }
});

test("default remote scope and read-only admission set resolve against registered MCP tools", () => {
  const client = new CompanyOsMcpClient({
    apiBase: "http://company-os.test",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    defaultCompanyId: "company-1",
    approvalMode: "strict",
  });
  const full = createCompanyOsMcpServer({ client, loadAuthFiles: false, reloadAuth: () => {} });
  const missing = [...COMPANY_OS_REMOTE_MCP_READ_ONLY_TOOLS].filter((name) => !full.registeredTools.has(name));
  assert.deepEqual(missing, [], "every read-only admissible remote tool must be a registered MCP tool");

  // The production bridge builds a runtime from the default scope on the first
  // initialize; an unknown name here would surface as a 500 on every session.
  const scoped = createCompanyOsMcpServer({
    client,
    toolScope: new Set(DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS),
    loadAuthFiles: false,
    reloadAuth: () => {},
  });
  assert.deepEqual(
    [...scoped.registeredTools].sort(),
    [...DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS].sort(),
  );
});

test("remote HTTP MCP with the default scope initializes and serves the verification tools", async () => {
  const requests: Array<{ url: string; init: RequestInit }> = [];
  const remoteConfig = config([...DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS]);
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    createRuntime: runtimeFactory(remoteConfig, requests),
    loadAuthFiles: false,
    recordRefusal: () => {},
  });

  try {
    const endpoint = await listeningAddress(server);
    const transport = new StreamableHTTPClientTransport(new URL(endpoint), {
      requestInit: { headers: { Authorization: "Bearer grok-secret" } },
      reconnectionOptions: {
        maxReconnectionDelay: 50,
        initialReconnectionDelay: 10,
        reconnectionDelayGrowFactor: 1,
        maxRetries: 0,
      },
    });
    const mcpClient = new Client({ name: "grok-default-scope-test", version: "1.0.0" });
    try {
      await mcpClient.connect(transport);
      const listed = await mcpClient.listTools();
      assert.deepEqual(
        listed.tools.map((tool) => tool.name).sort(),
        [...DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS].sort(),
      );

      const taskId = "11111111-1111-4111-8111-111111111111";
      const verified = await mcpClient.callTool({
        name: "company_os_verify_task",
        arguments: { company_id: "company-1", task_id: taskId },
      });
      assert.equal(verified.isError, undefined);
      assert.equal((verified.structuredContent as { schema?: string }).schema, "hsm.company_os.result.v1");
      assert.match(requests[0]?.url ?? "", new RegExp(`/api/company/companies/company-1/tasks/${taskId}/verify$`));
    } finally {
      await mcpClient.close();
    }
  } finally {
    await server.close();
  }
});
