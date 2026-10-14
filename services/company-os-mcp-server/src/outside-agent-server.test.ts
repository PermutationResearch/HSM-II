import assert from "node:assert/strict";
import { once } from "node:events";
import { request as httpRequest } from "node:http";
import test from "node:test";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { resolveOutsideAgentConfig, type OutsideAgentGrant } from "./outside-agent-config.js";
import { createOutsideAgentServer, validateOutsideRedirect } from "./outside-agent-server.js";
import type { OutsideAgentHost } from "./outside-agent-host.js";

function configuration() {
  return resolveOutsideAgentConfig({ HSM_COMPANY_ID: "company", HSM_COMPANY_PRINCIPAL_COMPANY_ID: "company",
    HSM_COMPANY_PRINCIPAL_TOKEN: "private-host-principal", HSM_COMPANY_OS_OUTSIDE_AGENT_DEVICE_ID: "desktop" });
}
async function fixture(mode: OutsideAgentGrant["mode"] = "read_only") {
  const config = configuration();
  const grant: OutsideAgentGrant = { id: "grant", company_id: "company", client_id: "client", mode, project_ids: ["project"], device_id: "desktop", sandbox: "workspace-write" };
  let active = true;
  let connected = 0;
  let closed = 0;
  let validReceipt = true;
  const calls: string[] = [];
  const receipts: unknown[] = [];
  const requests: { path: string; body: unknown }[] = [];
  const host: OutsideAgentHost = {
    async introspect(token) { return active && token === "access" ? grant : token === "other" ? { ...grant, id: "other-grant" } : undefined; },
    async request<T>(_method: "GET" | "POST", path: string, body?: unknown): Promise<T> {
      requests.push({ path, body });
      if (path === "/clients/client") return { client_name: "Test client", redirect_uris: ["http://localhost:8888/callback"] } as T;
      if (path === "/requests") return { request_id: "request" } as T;
      if (path === "/clients") return { client_id: "registered", ...(body as object) } as T;
      if (path === "/token") return { access_token: "access", token_type: "Bearer" } as T;
      if (path === "/actions") { receipts.push(body); return { action_id: validReceipt ? "00000000-0000-0000-0000-000000000001" : "malformed" } as T; }
      throw new Error("Unexpected host request");
    },
  };
  const runtime = createOutsideAgentServer({ config, host, async connectDesktop(approved) {
    connected++; assert.deepEqual(approved, grant);
    return {
      async listTools() { return ["list_chats", "send_message", "respond_to_input", "whoami"].map((name) => ({ name, inputSchema: { type: "object" as const } })); },
      async callTool(name) { calls.push(name); return { content: [{ type: "text", text: "ok" }] }; },
      async close() { closed++; },
    };
  } });
  runtime.httpServer.listen(0, "127.0.0.1");
  await once(runtime.httpServer, "listening");
  const address = runtime.httpServer.address();
  assert.ok(address && typeof address === "object");
  const base = `http://127.0.0.1:${address.port}`;
  config.resource = `${base}/mcp`;
  config.issuer = base;
  const headers = { Host: new URL(config.resource).host };
  const request = (path: string, init: RequestInit = {}) => fetch(`${base}${path}`, { ...init, headers: { ...headers, ...init.headers } });
  const client = new Client({ name: "test", version: "1" });
  const transport = new StreamableHTTPClientTransport(new URL(`${base}/mcp`), { requestInit: { headers: { ...headers, Authorization: "Bearer access" } } });
  return { runtime, config, grant, base, request, client, transport, calls, receipts, requests,
    revoke() { active = false; }, invalidReceipt() { validReceipt = false; }, counts() { return { connected, closed }; } };
}

test("outside agent discovery challenges unauthenticated clients without opening desktop", async () => {
  const f = await fixture();
  try {
    const response = await f.request("/mcp");
    assert.equal(response.status, 401);
    assert.match(response.headers.get("www-authenticate")!, /resource_metadata=/);
    const metadata = await (await f.request("/.well-known/oauth-authorization-server")).json();
    assert.deepEqual(metadata.code_challenge_methods_supported, ["S256"]);
    assert.equal(metadata.registration_endpoint, `${f.config.issuer}/oauth/register`);
    assert.equal(f.counts().connected, 0);
  } finally { await f.runtime.close(); }
});

test("PKCE authorization uses registered redirect and opens Company OS consent", async () => {
  const f = await fixture();
  try {
    const params = new URLSearchParams({ client_id: "client", redirect_uri: "http://localhost:8888/callback", resource: f.config.resource,
      response_type: "code", code_challenge_method: "S256", code_challenge: "A".repeat(43), state: "state" });
    const response = await f.request(`/oauth/authorize?${params}`, { redirect: "manual" });
    assert.equal(response.status, 303);
    const consent = new URL(response.headers.get("location")!);
    assert.equal(consent.origin, f.config.consoleOrigin);
    assert.equal(consent.pathname, "/outside-agents/authorize");
    assert.equal(consent.searchParams.get("request_id"), "request");
    params.set("redirect_uri", "https://attacker.example/callback");
    assert.equal((await f.request(`/oauth/authorize?${params}`, { redirect: "manual" })).status, 400);
    params.set("code_challenge_method", "plain");
    assert.equal((await f.request(`/oauth/authorize?${params}`)).status, 400);
    assert.equal(f.requests.filter((entry) => entry.path === "/requests").length, 1);
  } finally { await f.runtime.close(); }
});

test("DCR rejects unsafe redirects and token exchange requires exact resource", async () => {
  const f = await fixture();
  try {
    assert.throws(() => validateOutsideRedirect("http://example.com/callback"));
    const register = (redirect: string) => f.request("/oauth/register", { method: "POST", body: JSON.stringify({ client_name: "Agent", redirect_uris: [redirect] }) });
    assert.equal((await register("https://agent.example/callback")).status, 201);
    assert.equal((await register("file:///etc/passwd")).status, 400);
    assert.equal((await register("https://agent.example/callback?state=fixed")).status, 400);
    const params = new URLSearchParams({ grant_type: "refresh_token", refresh_token: "refresh", client_id: "client", resource: "https://attacker.example/mcp" });
    assert.equal((await f.request("/oauth/token", { method: "POST", headers: { "content-type": "application/x-www-form-urlencoded" }, body: params })).status, 400);
    assert.equal(f.requests.filter((entry) => entry.path === "/token").length, 0);
  } finally { await f.runtime.close(); }
});

test("read-only grant filters tools, refuses writes, and checks revocation for every request", async () => {
  const f = await fixture();
  try {
    await f.client.connect(f.transport);
    assert.deepEqual((await f.client.listTools()).tools.map((tool) => tool.name), ["list_chats"]);
    await assert.rejects(f.client.callTool({ name: "send_message", arguments: {} }), /outside the approved/);
    assert.deepEqual(f.calls, []);
    await f.client.callTool({ name: "list_chats", arguments: {} });
    assert.deepEqual(f.calls, ["list_chats"]);
    assert.equal(f.receipts.length, 2);
    f.revoke();
    await assert.rejects(f.client.listTools());
    assert.deepEqual(f.calls, ["list_chats"]);
  } finally { await f.client.close(); await f.runtime.close(); }
  assert.equal(f.counts().closed, 1);
});

test("manage-chat sessions refuse another valid grant's session ID", async () => {
  const f = await fixture("manage_chats");
  try {
    await f.client.connect(f.transport);
    assert.deepEqual((await f.client.listTools()).tools.map((tool) => tool.name), ["list_chats", "send_message"]);
    const response = await f.request("/mcp", { method: "POST", headers: { Authorization: "Bearer other", "mcp-session-id": f.transport.sessionId!, "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "send_message", arguments: {} } }) });
    assert.equal(response.status, 404);
    assert.deepEqual(f.calls, []);
    await f.client.callTool({ name: "send_message", arguments: {} });
    assert.deepEqual(f.calls, ["send_message"]);
  } finally { await f.client.close(); await f.runtime.close(); }
});

test("unexpected Host and browser Origin are rejected before auth", async () => {
  const f = await fixture();
  try {
    const status = await new Promise<number | undefined>((resolve, reject) => {
      const request = httpRequest(`${f.base}/.well-known/oauth-authorization-server`, { headers: { Host: "attacker.example" } }, (response) => {
        response.resume(); response.on("end", () => resolve(response.statusCode));
      });
      request.on("error", reject); request.end();
    });
    assert.equal(status, 403);
    assert.equal((await f.request("/mcp", { headers: { Origin: "https://attacker.example", Authorization: "Bearer access" } })).status, 403);
    assert.equal(f.counts().connected, 0);
  } finally { await f.runtime.close(); }
});

test("a malformed host action receipt cannot dispatch a desktop command", async () => {
  const f = await fixture("manage_chats");
  try {
    await f.client.connect(f.transport);
    f.invalidReceipt();
    await assert.rejects(f.client.callTool({ name: "send_message", arguments: {} }), /valid action receipt/);
    assert.deepEqual(f.calls, []);
  } finally { await f.client.close(); await f.runtime.close(); }
});
