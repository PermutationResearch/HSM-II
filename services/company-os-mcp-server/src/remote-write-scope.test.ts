import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  CallToolResultSchema,
  JSONRPCErrorSchema,
  JSONRPCResponseSchema,
  ListToolsResultSchema,
  type JSONRPCResponse,
} from "@modelcontextprotocol/sdk/types.js";

import {
  startCompanyOsRemoteMcpHttpServer,
  type CompanyOsRemoteMcpHttpServer,
} from "./http-mcp-server.js";
import {
  DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
  REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS,
  resolveCompanyOsRemoteMcpConfig,
  type CompanyOsRemoteMcpConfig,
} from "./remote-mcp-config.js";

/**
 * The remote write scope granted to grok-remote (owner decision, 2026-10-15):
 * a short, capped list of task tools may write on the session's own
 * confirm=true; everything else on the remote boundary still needs a cited
 * human approval, and approvals can never be decided from it.
 */

const OPERATOR = "operator-secret";
const PRINCIPAL = "grok-principal-secret";
const COMPANY = "11111111-1111-4111-8111-111111111111";
const OTHER_COMPANY = "22222222-2222-4222-8222-222222222222";
const TASK = "33333333-3333-4333-8333-333333333333";
// The HTTP boundary refuses unauthenticated/unscoped requests before it can
// identify the JSON-RPC request, so its error response has a null id.
const transportErrorSchema = JSONRPCErrorSchema.extend({
  id: JSONRPCErrorSchema.shape.id.nullable(),
});

function parseRpcReply(
  data: string,
): JSONRPCResponse | ReturnType<typeof transportErrorSchema.parse> {
  const value: unknown = JSON.parse(data);
  const response = JSONRPCResponseSchema.safeParse(value);
  return response.success ? response.data : transportErrorSchema.parse(value);
}

function config(overrides: Partial<CompanyOsRemoteMcpConfig> = {}): CompanyOsRemoteMcpConfig {
  return {
    apiBase: "http://company-os.test",
    apiBearerToken: "api-secret",
    companyId: COMPANY,
    principalToken: PRINCIPAL,
    principalCompanyId: COMPANY,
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
    toolScope: new Set([
      ...DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
      "company_os_create_task",
      "company_os_set_task_requires_human",
    ]),
    allowMutations: true,
    confirmTools: new Set(["company_os_create_task"]),
    allowedHosts: [],
    allowedOrigins: [],
    ...overrides,
  };
}

type HostCall = { method: string; url: string; headers: Headers };

/**
 * Answer the bridge's calls to the Company OS host and record every write.
 * Governed tools reload credentials from the environment before each call, so
 * the environment names the same stub host and an empty auth home.
 */
function stubHost(): { writes: HostCall[]; authHome: string; restore: () => void } {
  const authHome = mkdtempSync(join(tmpdir(), "remote-write-scope-"));
  const savedEnv = { ...process.env };
  Object.assign(process.env, {
    HSM_COMPANY_API_BASE: "http://company-os.test",
    HSM_COMPANY_API_BEARER_TOKEN: "api-secret",
    HSM_COMPANY_ID: COMPANY,
    HSM_COMPANY_PRINCIPAL_TOKEN: PRINCIPAL,
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: COMPANY,
    HSM_COMPANY_OS_AUTH_HOME: authHome,
    HSMII_HOME: authHome,
  });
  const original = globalThis.fetch;
  const writes: HostCall[] = [];
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = String(input instanceof Request ? input.url : input);
    if (!url.startsWith("http://company-os.test")) return original(input, init);
    const method = (init?.method ?? "GET").toUpperCase();
    if (url.endsWith("/external-effect-approvals")) {
      // No person has approved anything: admission records a pending request.
      return new Response(
        JSON.stringify({ status: "approval_required", approval_request_id: "pending-1" }),
        {
          status: 428,
          headers: { "content-type": "application/json" },
        },
      );
    }
    if (method !== "GET") writes.push({ method, url, headers: new Headers(init?.headers) });
    const body = url.includes("workflow-approvals")
      ? { approvals: [] }
      : { id: TASK, company_id: COMPANY };
    return new Response(JSON.stringify(body), {
      status: method === "GET" ? 200 : 201,
      headers: { "content-type": "application/json" },
    });
  }) as typeof fetch;
  return {
    writes,
    authHome,
    restore: () => {
      globalThis.fetch = original;
      for (const key of Object.keys(process.env)) if (!(key in savedEnv)) delete process.env[key];
      Object.assign(process.env, savedEnv);
      rmSync(authHome, { recursive: true, force: true });
    },
  };
}

async function start(
  remoteConfig: CompanyOsRemoteMcpConfig,
  options: { realRefusalRecorder?: boolean } = {},
): Promise<{ server: CompanyOsRemoteMcpHttpServer; url: string }> {
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: remoteConfig,
    loadAuthFiles: false,
    ...(options.realRefusalRecorder ? {} : { recordRefusal: () => {} }),
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("no port");
  return { server, url: `http://127.0.0.1:${address.port}/mcp` };
}

async function rpc(
  url: string,
  message: unknown,
  sessionId?: string,
): Promise<{ sessionId?: string; body?: ReturnType<typeof parseRpcReply> }> {
  const response = await fetch(url, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
      authorization: `Bearer ${OPERATOR}`,
      ...(sessionId ? { "mcp-session-id": sessionId } : {}),
    },
    body: JSON.stringify(message),
  });
  const text = await response.text();
  const data = response.headers.get("content-type")?.includes("text/event-stream")
    ? text
        .split("\n")
        .filter((line) => line.startsWith("data:"))
        .pop()
        ?.slice(5)
    : text;
  return {
    sessionId: response.headers.get("mcp-session-id") ?? sessionId,
    body: data ? parseRpcReply(data) : undefined,
  };
}

/** Open a session and call one tool; returns the tool result. */
async function callTool(
  url: string,
  name: string,
  args: Record<string, unknown>,
): Promise<{ isError: boolean; text: string }> {
  const init = await rpc(url, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "t", version: "1" },
    },
  });
  await rpc(url, { jsonrpc: "2.0", method: "notifications/initialized" }, init.sessionId);
  const called = await rpc(
    url,
    { jsonrpc: "2.0", id: 2, method: "tools/call", params: { name, arguments: args } },
    init.sessionId,
  );
  const result =
    called.body && "result" in called.body
      ? CallToolResultSchema.parse(called.body.result)
      : undefined;
  const error = called.body && "error" in called.body ? called.body.error : undefined;
  const text = (result?.content ?? [])
    .map((part) => (part.type === "text" ? part.text : ""))
    .join("\n");
  return {
    isError: result?.isError === true || error !== undefined,
    text: text || JSON.stringify(error ?? ""),
  };
}

test("the remote confirmable write list is exactly the five owner-approved task tools", () => {
  assert.deepEqual([...REMOTE_MCP_CONFIRMABLE_WRITE_TOOLS].sort(), [
    "company_os_append_task_evidence",
    "company_os_create_task",
    "company_os_execute_task",
    "company_os_set_task_state",
    "company_os_steer",
  ]);
});

test("configuration refuses confirm tools outside the cap or outside the allowlist", () => {
  const env = {
    HSM_COMPANY_ID: COMPANY,
    HSM_COMPANY_PRINCIPAL_TOKEN: PRINCIPAL,
    HSM_COMPANY_OS_REMOTE_MCP_TOKEN: OPERATOR,
    HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS: "1",
    HSM_COMPANY_OS_REMOTE_MCP_TOOLS:
      "company_os_health,company_os_create_task,company_os_set_task_requires_human",
  };
  assert.throws(
    () =>
      resolveCompanyOsRemoteMcpConfig({
        ...env,
        HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS: "company_os_set_task_requires_human",
      }),
    /may only name/,
    "a write outside the cap can never be confirm-gated",
  );
  assert.throws(
    () =>
      resolveCompanyOsRemoteMcpConfig({
        ...env,
        HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS: "company_os_steer",
      }),
    /outside the allowlist/,
  );
  const resolved = resolveCompanyOsRemoteMcpConfig({
    ...env,
    HSM_COMPANY_OS_REMOTE_MCP_CONFIRM_TOOLS: "company_os_create_task",
  });
  assert.deepEqual([...(resolved.confirmTools ?? [])], ["company_os_create_task"]);
  assert.equal(
    resolveCompanyOsRemoteMcpConfig(env).confirmTools?.size,
    0,
    "nothing is confirm-gated unless named",
  );
});

test("a confirmed allow-listed write reaches the host once, as the bridge's own principal", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const result = await callTool(url, "company_os_create_task", {
      title: "[grok-remote verification] safe to delete",
      confirm: true,
    });
    assert.equal(result.isError, false, result.text);
    assert.equal(host.writes.length, 1);
    assert.equal(host.writes[0].method, "POST");
    assert.equal(host.writes[0].headers.get("Idempotency-Key"), null);
    assert.match(host.writes[0].url, new RegExp(`/api/company/companies/${COMPANY}/tasks$`));
    assert.ok(
      [...host.writes[0].headers.values()].includes(PRINCIPAL),
      "the write carries the bridge principal's credential, so the host attributes and scopes it",
    );
  } finally {
    await server.close();
    host.restore();
  }
});

test("task creation preserves the caller's key across MCP retries and a new intent", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const keys = ["task:first", "task:first", "task:second"];
    for (const key of keys) {
      const result = await callTool(url, "company_os_create_task", {
        title: "Prepare the digest",
        confirm: true,
        idempotency_key: key,
      });
      assert.equal(result.isError, false, result.text);
    }
    assert.deepEqual(
      host.writes.map(({ headers }) => headers.get("Idempotency-Key")),
      keys,
    );
  } finally {
    await server.close();
    host.restore();
  }
});

test("a blank task key cannot silently become an unkeyed write", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const result = await callTool(url, "company_os_create_task", {
      title: "Prepare the digest",
      confirm: true,
      idempotency_key: "   ",
    });
    assert.equal(result.isError, true);
    assert.equal(host.writes.length, 0);
  } finally {
    await server.close();
    host.restore();
  }
});

test("the machine's active owner binding never replaces the bridge's principal on a write", async () => {
  const host = stubHost();
  // The person's selected company on this machine, with an owner credential.
  writeFileSync(
    join(host.authHome, "company-os-active-company.env"),
    `HSM_ACTIVE_COMPANY_SCHEMA=hsm.company_os.active_company.v1\nHSM_COMPANY_ID=${COMPANY}\n`,
    { mode: 0o600 },
  );
  mkdirSync(join(host.authHome, "company-os-tenants"), { mode: 0o700 });
  writeFileSync(
    join(host.authHome, "company-os-tenants", `${COMPANY}.env`),
    `HSM_COMPANY_ID=${COMPANY}\nHSM_PRINCIPAL_TOKEN=owner-principal-secret\n`,
    { mode: 0o600 },
  );
  const { server, url } = await start(config());
  try {
    const result = await callTool(url, "company_os_create_task", {
      title: "attribution",
      confirm: true,
    });
    assert.equal(result.isError, false, result.text);
    assert.equal(host.writes.length, 1);
    const sent = [...host.writes[0].headers.values()];
    assert.ok(sent.includes(PRINCIPAL), "the write carries the bridge principal");
    assert.ok(
      !sent.includes("owner-principal-secret"),
      "the owner's credential is never sent for a remote caller",
    );
  } finally {
    await server.close();
    host.restore();
  }
});

test("without confirm, an allow-listed write is refused and nothing reaches the host", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const result = await callTool(url, "company_os_create_task", { title: "no confirm" });
    assert.equal(result.isError, true);
    assert.match(result.text, /approval/i);
    assert.equal(host.writes.length, 0);
  } finally {
    await server.close();
    host.restore();
  }
});

test("a write outside the confirm list still needs a person to approve that exact request", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const result = await callTool(url, "company_os_set_task_requires_human", {
      task_id: TASK,
      requires_human: false,
      confirm: true,
    });
    assert.equal(result.isError, true);
    assert.match(result.text, /approval/i);
    assert.equal(host.writes.length, 0);
  } finally {
    await server.close();
    host.restore();
  }
});

test("approvals cannot be decided from the remote session, even with confirm=true", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const init = await rpc(url, {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: "2025-06-18",
        capabilities: {},
        clientInfo: { name: "t", version: "1" },
      },
    });
    await rpc(url, { jsonrpc: "2.0", method: "notifications/initialized" }, init.sessionId);
    const listed = await rpc(url, { jsonrpc: "2.0", id: 2, method: "tools/list" }, init.sessionId);
    assert.ok(
      listed.body && "result" in listed.body,
      "tools/list returns a successful MCP response",
    );
    const names = ListToolsResultSchema.parse(listed.body.result).tools.map((tool) => tool.name);
    assert.deepEqual(
      names.filter((name) => /approv/.test(name)).sort(),
      ["company_os_list_approvals", "company_os_show_approval"],
      "only approval reads are offered",
    );
    const result = await callTool(url, "company_os_decide_approval", {
      approval_id: "44444444-4444-4444-8444-444444444444",
      decision: "approved",
      confirm: true,
    });
    assert.equal(result.isError, true);
    assert.equal(host.writes.length, 0);
  } finally {
    await server.close();
    host.restore();
  }
});

test("a confirmed write naming another company is refused before it reaches the host", async () => {
  const host = stubHost();
  const { server, url } = await start(config());
  try {
    const result = await callTool(url, "company_os_create_task", {
      company_id: OTHER_COMPANY,
      title: "elsewhere",
      confirm: true,
    });
    assert.equal(result.isError, true);
    assert.equal(host.writes.length, 0);
  } finally {
    await server.close();
    host.restore();
  }
});

test("a person's agent-app session does not inherit confirm-gated writes", async () => {
  const host = stubHost();
  const agentToken = `hsmaa_${"a".repeat(43)}`;
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: config({
      inboundToken: "",
      agentAppAuth: {
        issuer: "https://console.example",
        resource: "https://mcp.example/mcp",
        path: "/mcp",
        allowSharedToken: false,
      },
    }),
    loadAuthFiles: false,
    recordRefusal: () => {},
    agentAppIntrospect: async (token) =>
      token === agentToken
        ? {
            subject: "agent-app-0000000000000000000a",
            sessionId: "s1",
            clientId: "https://agent.example/c.json",
            scopes: ["company_os:tasks"],
            accessToken: token,
          }
        : undefined,
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("no port");
  const url = `http://127.0.0.1:${address.port}/mcp`;
  const post = (message: unknown, sessionId?: string) =>
    fetch(url, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        authorization: `Bearer ${agentToken}`,
        ...(sessionId ? { "mcp-session-id": sessionId } : {}),
      },
      body: JSON.stringify(message),
    });
  try {
    const init = await post({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: "2025-06-18",
        capabilities: {},
        clientInfo: { name: "t", version: "1" },
      },
    });
    const sessionId = init.headers.get("mcp-session-id") ?? undefined;
    await init.text();
    await (await post({ jsonrpc: "2.0", method: "notifications/initialized" }, sessionId)).text();
    const called = await post(
      {
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: { name: "company_os_create_task", arguments: { title: "x", confirm: true } },
      },
      sessionId,
    );
    const text = await called.text();
    assert.match(text, /approval/i);
    assert.equal(host.writes.length, 0);
  } finally {
    await server.close();
    host.restore();
  }
});

test("a refused remote call leaves a refusal receipt in the governance ledger", async () => {
  const host = stubHost();
  const failures: unknown[] = [];
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: config(),
    loadAuthFiles: false,
    onRefusalReceiptFailure: (_observation, error) => failures.push(error),
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("no port");
  const url = `http://127.0.0.1:${address.port}/mcp`;
  try {
    await callTool(url, "company_os_create_task", {
      company_id: OTHER_COMPANY,
      title: "elsewhere",
      confirm: true,
    });
    await new Promise((done) => setTimeout(done, 100));
    assert.deepEqual(failures.map(String), [], "the receipt append itself must not be refused");
    const receipts = host.writes.filter((write) =>
      write.url.endsWith(`/companies/${COMPANY}/governance/events`),
    );
    assert.equal(receipts.length, 1, "one refusal receipt, in the bridge's own company");
  } finally {
    await server.close();
    host.restore();
  }
});
