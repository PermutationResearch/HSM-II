import assert from "node:assert/strict";
import test from "node:test";

import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";

import { CUSTOMER_REQUEST_STATUS_TOOL } from "./customer-agent-mcp.js";
import { startCompanyOsRemoteMcpHttpServer, type CompanyOsRemoteMcpHttpServer } from "./http-mcp-server.js";
import { resolveCompanyOsRemoteMcpConfig, type CompanyOsRemoteMcpConfig } from "./remote-mcp-config.js";

const COMPANY = "0b5c2a9e-6f0e-4c7a-9d3b-2f1e8a7c6d5e";
const ISSUER = `https://console.example/oauth/${COMPANY}`;
const AGENT_TOKEN = `hsmca_${"b".repeat(64)}`;

function env(extra: Record<string, string> = {}): Record<string, string> {
  return {
    HSM_COMPANY_API_BASE: "http://127.0.0.1:3847",
    HSM_COMPANY_ID: COMPANY,
    HSM_COMPANY_PRINCIPAL_TOKEN: "principal-secret",
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: COMPANY,
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: "operator-secret",
    ...extra,
  };
}

function config(customerAgent: boolean): CompanyOsRemoteMcpConfig {
  const resolved = resolveCompanyOsRemoteMcpConfig(
    env(
      customerAgent
        ? {
            HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER: ISSUER,
            HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
          }
        : {},
    ),
  );
  return { ...resolved, port: 0, apiBase: "http://company-os.test", apiBearerToken: "api-secret" };
}

async function start(
  remoteConfig: CompanyOsRemoteMcpConfig,
  upstreamStatus: number,
  calls: Array<{ url: string; headers: Headers }>,
): Promise<{ server: CompanyOsRemoteMcpHttpServer; origin: string }> {
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    loadAuthFiles: false,
    recordRefusal: () => {},
    createRuntime: () => {
      throw new Error("the operator runtime must not be created for customer-agent traffic");
    },
    customerAgentFetch: async (input, init) => {
      calls.push({ url: input, headers: new Headers(init.headers) });
      return Response.json(
        upstreamStatus === 200
          ? { customer: { name: "Alice Tenant" }, requests: [{ title: "Leaking tap", status: "linked" }] }
          : { error: "invalid_token" },
        { status: upstreamStatus },
      );
    },
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("test server has no port");
  return { server, origin: `http://127.0.0.1:${address.port}` };
}

test("the customer-agent endpoint is opt-in and bound to this company's issuer", () => {
  assert.equal(config(false).customerAgent, undefined);
  assert.deepEqual(config(true).customerAgent, {
    issuer: ISSUER,
    resource: "https://mcp.example/mcp/customer",
    path: "/mcp/customer",
  });
  assert.throws(
    () =>
      resolveCompanyOsRemoteMcpConfig(
        env({
          HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER: "https://console.example/oauth/another-company",
          HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL: "https://mcp.example",
        }),
      ),
    /issuer for this company/,
  );
  assert.throws(
    () => resolveCompanyOsRemoteMcpConfig(env({ HSM_COMPANY_OS_REMOTE_MCP_CUSTOMER_AGENT_ISSUER: ISSUER })),
    /HSM_COMPANY_OS_REMOTE_MCP_PUBLIC_URL/,
  );
});

test("metadata is served only when the customer endpoint is configured", async () => {
  const off = await start(config(false), 200, []);
  try {
    const response = await fetch(`${off.origin}/.well-known/oauth-protected-resource/mcp/customer`);
    assert.equal(response.status, 404);
  } finally {
    await off.server.close();
  }
  const on = await start(config(true), 200, []);
  try {
    const response = await fetch(`${on.origin}/.well-known/oauth-protected-resource/mcp/customer`);
    assert.equal(response.status, 200);
    const metadata = await response.json();
    assert.deepEqual(metadata.authorization_servers, [ISSUER]);
    assert.equal(metadata.resource, "https://mcp.example/mcp/customer");
  } finally {
    await on.server.close();
  }
});

test("the customer endpoint refuses missing, operator, and rejected tokens with an OAuth challenge", async () => {
  const calls: Array<{ url: string; headers: Headers }> = [];
  const { server, origin } = await start(config(true), 401, calls);
  try {
    const post = (authorization?: string) =>
      fetch(`${origin}/mcp/customer`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
          ...(authorization ? { authorization } : {}),
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
      });
    const missing = await post();
    assert.equal(missing.status, 401);
    assert.match(
      missing.headers.get("www-authenticate") ?? "",
      /resource_metadata="https:\/\/mcp\.example\/\.well-known\/oauth-protected-resource\/mcp\/customer"/,
    );
    const operator = await post("Bearer operator-secret");
    assert.equal(operator.status, 401, "the operator bearer is not a customer-agent token");
    assert.equal(calls.length, 0, "malformed tokens never reach the host");
    const revoked = await post(`Bearer ${AGENT_TOKEN}`);
    assert.equal(revoked.status, 401);
    assert.match(revoked.headers.get("www-authenticate") ?? "", /error="invalid_token"/);
  } finally {
    await server.close();
  }
});

test("a consenting customer's agent sees one read-only tool backed by its own token", async () => {
  const calls: Array<{ url: string; headers: Headers }> = [];
  const { server, origin } = await start(config(true), 200, calls);
  const client = new Client({ name: "personal-agent-test", version: "0.0.1" });
  try {
    await client.connect(
      new StreamableHTTPClientTransport(new URL(`${origin}/mcp/customer`), {
        requestInit: { headers: { authorization: `Bearer ${AGENT_TOKEN}` } },
      }),
    );
    const tools = await client.listTools();
    assert.deepEqual(tools.tools.map((tool) => tool.name), [CUSTOMER_REQUEST_STATUS_TOOL]);
    assert.equal(tools.tools[0].annotations?.readOnlyHint, true);
    const result = await client.callTool({ name: CUSTOMER_REQUEST_STATUS_TOOL, arguments: {} });
    const content = Array.isArray(result.content) ? result.content : [];
    assert.match(JSON.stringify(content), /Leaking tap/);
    const last = calls.at(-1);
    assert.ok(last);
    assert.equal(last.url, `http://company-os.test/api/company/companies/${COMPANY}/customer-agent/v1/requests`);
    assert.equal(last.headers.get("x-hsm-customer-agent-token"), AGENT_TOKEN);
    assert.equal(last.headers.get("authorization"), "Bearer api-secret");
    assert.equal(last.headers.get("x-hsm-principal-token"), null, "the bridge's principal never rides along");
  } finally {
    await client.close().catch(() => {});
    await server.close();
  }
});
