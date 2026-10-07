import assert from "node:assert/strict";
import test from "node:test";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";

import {
  agentAppChallenge,
  createAgentAppIntrospector,
  type AgentAppAuthConfig,
  type AgentAppPrincipal,
} from "./agent-app-auth.js";
import {
  startCompanyOsRemoteMcpHttpServer,
  type CompanyOsRemoteMcpHttpServer,
} from "./http-mcp-server.js";
import { resolveCompanyOsRemoteMcpConfig, type CompanyOsRemoteMcpConfig } from "./remote-mcp-config.js";

const AGENT_APP: AgentAppAuthConfig = {
  issuer: "https://console.example",
  resource: "https://mcp.example/mcp",
  path: "/mcp",
  allowSharedToken: false,
};

const ALICE = `hsmp_${"a".repeat(64)}`;
const BOB = `hsmp_${"b".repeat(64)}`;

function principal(token: string, sessionId: string): AgentAppPrincipal {
  return {
    subject: `agent-app-${sessionId.padEnd(20, "0")}`,
    sessionId,
    clientId: "https://agent.example/client.json",
    scopes: ["company_os:tasks"],
    accessToken: token,
  };
}

function config(overrides: Partial<CompanyOsRemoteMcpConfig> = {}): CompanyOsRemoteMcpConfig {
  return {
    apiBase: "http://company-os.test",
    apiBearerToken: "api-secret",
    companyId: "company-1",
    principalToken: "operator-principal-secret",
    principalCompanyId: "company-1",
    actor: "operator-bridge",
    approvalMode: "strict",
    inboundToken: "",
    host: "127.0.0.1",
    port: 0,
    path: "/mcp",
    maxBodyBytes: 256 * 1024,
    maxRequestsPerMinute: 100,
    maxSessions: 4,
    sessionIdleTtlMs: 60_000,
    maxRateLimitKeys: 8,
    toolScope: new Set(["company_os_get_company"]),
    allowMutations: false,
    allowedHosts: [],
    allowedOrigins: [],
    agentAppAuth: AGENT_APP,
    ...overrides,
  };
}

async function start(remoteConfig: CompanyOsRemoteMcpConfig): Promise<{ server: CompanyOsRemoteMcpHttpServer; base: string }> {
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    loadAuthFiles: false,
    recordRefusal: () => {},
    agentAppIntrospect: async (token) =>
      token === ALICE ? principal(ALICE, "alice") : token === BOB ? principal(BOB, "bob") : undefined,
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("no port");
  return { server, base: `http://127.0.0.1:${address.port}` };
}

/** Route the default runtime's host calls to a recorder; everything else is real fetch. */
function stubHostFetch(): { requests: Array<{ url: string; headers: Headers }>; restore: () => void } {
  const original = globalThis.fetch;
  const requests: Array<{ url: string; headers: Headers }> = [];
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input instanceof Request ? input.url : input);
    if (url.startsWith("http://company-os.test")) {
      requests.push({ url, headers: new Headers(init?.headers) });
      return new Response(JSON.stringify({ company: { id: "company-1" } }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return original(input, init);
  }) as typeof fetch;
  return { requests, restore: () => (globalThis.fetch = original) };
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

test("the bridge publishes RFC 9728 metadata naming the Console as its authorization server", async () => {
  const { server, base } = await start(config());
  try {
    const response = await fetch(`${base}/.well-known/oauth-protected-resource/mcp`);
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), {
      resource: "https://mcp.example/mcp",
      authorization_servers: ["https://console.example"],
      scopes_supported: [
        "company_os:connectors",
        "company_os:customers",
        "company_os:memory",
        "company_os:tasks",
        "company_os:tools",
        "company_os:validation",
        "company_os:workspace_files",
      ],
      bearer_methods_supported: ["header"],
      resource_name: "Company OS (MCP)",
    });
  } finally {
    await server.close();
  }
});

test("unauthenticated and invalid-token requests get a challenge pointing at the metadata", async () => {
  const { server, base } = await start(config());
  try {
    const missing = await fetch(`${base}/mcp`, initialize());
    assert.equal(missing.status, 401);
    assert.equal(
      missing.headers.get("www-authenticate"),
      'Bearer resource_metadata="https://mcp.example/.well-known/oauth-protected-resource/mcp"',
    );
    const invalid = await fetch(`${base}/mcp`, initialize(`hsmp_${"z".repeat(64)}`));
    assert.equal(invalid.status, 401);
    assert.match(invalid.headers.get("www-authenticate") ?? "", /^Bearer error="invalid_token", resource_metadata=/);
  } finally {
    await server.close();
  }
});

test("with OAuth on, the shared operator token is refused unless explicitly allowed", async () => {
  const off = await start(config({ inboundToken: "" }));
  try {
    assert.equal((await fetch(`${off.base}/mcp`, initialize("shared-operator-secret"))).status, 401);
  } finally {
    await off.server.close();
  }
  const on = await start(config({ inboundToken: "shared-operator-secret" }));
  try {
    assert.notEqual((await fetch(`${on.base}/mcp`, initialize("shared-operator-secret"))).status, 401);
  } finally {
    await on.server.close();
  }
});

test("an agent-app session acts as that person's principal and cannot be used by another", async () => {
  const host = stubHostFetch();
  const { server, base } = await start(config());
  try {
    const transport = new StreamableHTTPClientTransport(new URL(`${base}/mcp`), {
      requestInit: { headers: { Authorization: `Bearer ${ALICE}` } },
      reconnectionOptions: {
        maxReconnectionDelay: 50,
        initialReconnectionDelay: 10,
        reconnectionDelayGrowFactor: 1,
        maxRetries: 0,
      },
    });
    const client = new Client({ name: "agent-app-test", version: "1.0.0" });
    try {
      await client.connect(transport);
      const result = await client.callTool({ name: "company_os_get_company", arguments: { company_id: "company-1" } });
      assert.equal(result.isError, undefined, JSON.stringify(result));
      const call = host.requests.find((request) => request.url.endsWith("/api/company/companies/company-1"));
      assert.ok(call, "the tool call reached the host");
      assert.equal(call.headers.get("x-hsm-principal-token"), ALICE, "the person's token, not the operator's");
      assert.equal(call.headers.get("authorization"), "Bearer api-secret", "the bridge's own transport bearer");

      const sessionId = transport.sessionId;
      assert.ok(sessionId);
      const hijack = await fetch(`${base}/mcp`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
          authorization: `Bearer ${BOB}`,
          "mcp-session-id": sessionId,
          "mcp-protocol-version": "2025-06-18",
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 9, method: "tools/list", params: {} }),
      });
      assert.equal(hijack.status, 404, "another principal cannot use this session");
    } finally {
      await client.close();
    }
  } finally {
    host.restore();
    await server.close();
  }
});

test("the introspector requires an active token for exactly this resource and caches only positives", async () => {
  let calls = 0;
  let answer: Record<string, unknown> = {
    active: true,
    sub: "agent-app-00000000000000000001",
    session_id: "11111111-1111-1111-1111-111111111111",
    client_id: "https://agent.example/client.json",
    aud: "https://mcp.example/mcp",
    scope: "company_os:tasks company_os:memory",
    exp: 2_000_000_000,
  };
  const seen: Array<Record<string, unknown>> = [];
  const introspect = createAgentAppIntrospector({
    config: AGENT_APP,
    apiBase: "http://host.test/",
    apiBearerToken: "api-secret",
    companyId: "company-1",
    now: () => 1_000_000_000_000,
    fetchImpl: async (input, init) => {
      calls += 1;
      assert.equal(input, "http://host.test/api/company/agent-app-auth/introspect");
      assert.equal(new Headers(init.headers).get("authorization"), "Bearer api-secret");
      seen.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify(answer), { status: 200 });
    },
  });
  const resolved = await introspect(ALICE);
  assert.equal(resolved?.subject, "agent-app-00000000000000000001");
  assert.deepEqual(resolved?.scopes, ["company_os:tasks", "company_os:memory"]);
  assert.deepEqual(seen[0], { company_id: "company-1", token: ALICE, resource: "https://mcp.example/mcp" });
  await introspect(ALICE);
  assert.equal(calls, 1, "a positive answer is cached");

  answer = { ...answer, aud: "https://other.example/mcp" };
  assert.equal(await introspect(BOB), undefined, "a token for another resource is refused");
  answer = { active: false };
  assert.equal(await introspect(`hsmp_${"c".repeat(64)}`), undefined);
  assert.equal(await introspect(`hsmp_${"c".repeat(64)}`), undefined);
  assert.equal(calls, 4, "negative answers are not cached");
  assert.equal(await introspect("short"), undefined);
  assert.equal(calls, 4, "malformed tokens never reach the host");
});

test("configuration: OAuth makes the shared token optional and requires a public URL", () => {
  const env = {
    HSM_COMPANY_ID: "company-1",
    HSM_COMPANY_PRINCIPAL_TOKEN: "operator-principal-secret",
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: "company-1",
    HSM_COMPANY_API_BEARER_TOKEN: "api-secret",
  };
  assert.throws(() => resolveCompanyOsRemoteMcpConfig(env), /HSM_COMPANY_OS_REMOTE_MCP_TOKEN/);
  assert.throws(
    () => resolveCompanyOsRemoteMcpConfig({ ...env, HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER: "https://console.example" }),
    /HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL/,
  );
  const oauth = resolveCompanyOsRemoteMcpConfig({
    ...env,
    HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER: "https://console.example/",
    HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: "ignored-shared-secret",
  });
  assert.equal(oauth.inboundToken, "", "the shared token is off by default once OAuth is configured");
  assert.deepEqual(oauth.agentAppAuth, {
    issuer: "https://console.example",
    resource: "https://mcp.example/mcp",
    path: "/mcp",
    allowSharedToken: false,
  });
  const both = resolveCompanyOsRemoteMcpConfig({
    ...env,
    HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER: "https://console.example",
    HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: "shared-secret",
    HSM_COMPANY_OS_REMOTE_MCP_ALLOW_SHARED_TOKEN: "1",
  });
  assert.equal(both.inboundToken, "shared-secret");
  assert.throws(
    () =>
      resolveCompanyOsRemoteMcpConfig({
        ...env,
        HSM_COMPANY_OS_REMOTE_MCP_AGENT_APP_ISSUER: "http://console.example",
        HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
      }),
    /must use https/,
  );
  assert.equal(
    agentAppChallenge(oauth.agentAppAuth!),
    'Bearer resource_metadata="https://mcp.example/.well-known/oauth-protected-resource/mcp"',
  );
});
