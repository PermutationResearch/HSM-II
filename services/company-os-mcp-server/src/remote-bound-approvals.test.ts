import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { z } from "zod";

import { remoteMcpApprovalKey } from "./client.js";
import {
  startCompanyOsRemoteMcpHttpServer,
  type CompanyOsRemoteMcpHttpServer,
} from "./http-mcp-server.js";
import {
  DEFAULT_COMPANY_OS_REMOTE_MCP_TOOLS,
  type CompanyOsRemoteMcpConfig,
} from "./remote-mcp-config.js";

/**
 * Bound mode on the remote boundary: a write that is not a capped
 * confirm-gated tool runs only when Company OS admits that exact request on
 * its external-effect approval route — decided by a person, consumed once,
 * receipted by the host. The bridge never judges an approval itself.
 */

const OPERATOR = "operator-secret";
const PRINCIPAL = "bridge-principal-secret";
const COMPANY = "11111111-1111-4111-8111-111111111111";
const TASK = "33333333-3333-4333-8333-333333333333";
const APPROVAL = "55555555-5555-4555-8555-555555555555";

type Admission = "allowed" | "pending" | "rejected";
type HostCall = { method: string; url: string; body: Record<string, unknown> };
const hostBodySchema = z.record(z.unknown());
const admissionBodySchema = z.object({ tool_name: z.string(), approval_key: z.string() });

function config(): CompanyOsRemoteMcpConfig {
  return {
    apiBase: "http://company-os.test",
    apiBearerToken: "api-secret",
    companyId: COMPANY,
    principalToken: PRINCIPAL,
    principalCompanyId: COMPANY,
    actor: "remote-bridge",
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
      "company_os_set_task_requires_human",
    ]),
    allowMutations: true,
    confirmTools: new Set(),
    allowedHosts: [],
    allowedOrigins: [],
  };
}

/** A Company OS host whose admission answer the test chooses; records every write. */
function stubHost(admission: () => Admission): { writes: HostCall[]; restore: () => void } {
  const authHome = mkdtempSync(join(tmpdir(), "remote-bound-approvals-"));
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
    if (method !== "GET") {
      const body = hostBodySchema.parse(
        typeof init?.body === "string" ? JSON.parse(init.body) : undefined,
      );
      writes.push({ method, url, body });
    }
    const json = (status: number, payload: unknown) =>
      new Response(JSON.stringify(payload), {
        status,
        headers: { "content-type": "application/json" },
      });
    if (url.endsWith("/external-effect-approvals")) {
      const outcome = admission();
      if (outcome === "allowed")
        return json(200, { status: "allowed", approval_request_id: APPROVAL, one_shot: true });
      if (outcome === "pending")
        return json(428, { status: "approval_required", approval_request_id: APPROVAL });
      return json(403, {
        status: "approval_rejected",
        approval_request_id: APPROVAL,
        decided_by: "owner",
      });
    }
    return json(method === "GET" ? 200 : 201, { id: TASK, requires_human: false });
  }) as typeof fetch;
  return {
    writes,
    restore: () => {
      globalThis.fetch = original;
      for (const key of Object.keys(process.env)) if (!(key in savedEnv)) delete process.env[key];
      Object.assign(process.env, savedEnv);
      rmSync(authHome, { recursive: true, force: true });
    },
  };
}

async function start(): Promise<{ server: CompanyOsRemoteMcpHttpServer; url: string }> {
  const server = await startCompanyOsRemoteMcpHttpServer({
    config: config(),
    loadAuthFiles: false,
    recordRefusal: () => {},
  });
  const address = server.httpServer.address();
  if (!address || typeof address === "string") throw new Error("no port");
  return { server, url: `http://127.0.0.1:${address.port}/mcp` };
}

async function callTool(
  url: string,
  args: Record<string, unknown>,
): Promise<{ isError: boolean; text: string }> {
  let sessionId: string | undefined;
  const post = async (message: unknown) => {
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
    sessionId = response.headers.get("mcp-session-id") ?? sessionId;
    const text = await response.text();
    const data = response.headers.get("content-type")?.includes("text/event-stream")
      ? text
          .split("\n")
          .filter((line) => line.startsWith("data:"))
          .pop()
          ?.slice(5)
      : text;
    return data ? JSON.parse(data) : undefined;
  };
  await post({
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "t", version: "1" },
    },
  });
  await post({ jsonrpc: "2.0", method: "notifications/initialized" });
  const reply = await post({
    jsonrpc: "2.0",
    id: 2,
    method: "tools/call",
    params: { name: "company_os_set_task_requires_human", arguments: args },
  });
  const result = reply?.result ?? {};
  return {
    isError: result.isError === true || reply?.error !== undefined,
    text: (result.content ?? []).map((part: { text?: string }) => part.text ?? "").join("\n"),
  };
}

const WRITE = { task_id: TASK, requires_human: false, reason: "release for review" };

test("without confirm, a bound write is a dry run: nothing is sent and no approval is filed", async () => {
  const host = stubHost(() => "allowed");
  const { server, url } = await start();
  try {
    const result = await callTool(url, WRITE);
    assert.equal(result.isError, true);
    assert.match(result.text, /approval/i);
    assert.deepEqual(host.writes, []);
  } finally {
    await server.close();
    host.restore();
  }
});

test("a confirmed bound write files a pending approval for its exact request and sends nothing", async () => {
  const host = stubHost(() => "pending");
  const { server, url } = await start();
  try {
    const result = await callTool(url, { ...WRITE, confirm: true });
    assert.equal(result.isError, true);
    assert.match(result.text, new RegExp(APPROVAL), "the result names the pending approval");
    assert.equal(host.writes.length, 1, "only the admission request left the bridge");
    const admission = host.writes[0];
    assert.match(admission.url, new RegExp(`/companies/${COMPANY}/external-effect-approvals$`));
    const admissionBody = admissionBodySchema.parse(admission.body);
    assert.equal(admissionBody.tool_name, "remote_mcp:company_os_set_task_requires_human");
    const mutation = host.writes.find((write) => !write.url.endsWith("/external-effect-approvals"));
    assert.equal(mutation, undefined);
    assert.match(admissionBody.approval_key, /^approval:v1:[0-9a-f]{64}$/);
  } finally {
    await server.close();
    host.restore();
  }
});

test("once a person approves that exact request, the retry is admitted and sent exactly once", async () => {
  const host = stubHost(() => "allowed");
  const { server, url } = await start();
  try {
    const result = await callTool(url, { ...WRITE, confirm: true });
    assert.equal(result.isError, false, result.text);
    assert.deepEqual(
      host.writes.map((write) => write.url.replace("http://company-os.test", "")),
      [
        `/api/company/companies/${COMPANY}/external-effect-approvals`,
        `/api/company/tasks/${TASK}/requires-human`,
      ],
      "admission first, then the one write it admitted",
    );
    const [admission, mutation] = host.writes;
    const admissionBody = admissionBodySchema.parse(admission.body);
    assert.equal(
      admissionBody.approval_key,
      remoteMcpApprovalKey({
        companyId: COMPANY,
        method: mutation.method,
        path: new URL(mutation.url).pathname,
        body: mutation.body,
      }),
      "the approval covers exactly the request that was sent",
    );
  } finally {
    await server.close();
    host.restore();
  }
});

test("a rejected request is refused and never sent", async () => {
  const host = stubHost(() => "rejected");
  const { server, url } = await start();
  try {
    const result = await callTool(url, { ...WRITE, confirm: true });
    assert.equal(result.isError, true);
    assert.match(result.text, /rejected/i);
    assert.equal(
      host.writes.filter((write) => !write.url.endsWith("/external-effect-approvals")).length,
      0,
    );
  } finally {
    await server.close();
    host.restore();
  }
});

test("an approval key names one exact request and ignores per-attempt identifiers", () => {
  const base = {
    companyId: COMPANY,
    method: "POST",
    path: `/api/company/tasks/${TASK}/requires-human`,
    body: { requires_human: false },
  };
  const key = remoteMcpApprovalKey(base);
  assert.equal(
    remoteMcpApprovalKey({ ...base, companyId: COMPANY.toUpperCase() }),
    key,
    "company case does not matter",
  );
  assert.equal(
    remoteMcpApprovalKey({ ...base, body: { requires_human: false, idempotency_key: "retry-2" } }),
    key,
  );
  assert.equal(
    remoteMcpApprovalKey({ ...base, body: { invocationId: "x", requires_human: false } }),
    key,
  );
  assert.notEqual(
    remoteMcpApprovalKey({ ...base, body: { requires_human: true } }),
    key,
    "a different effect needs its own approval",
  );
  assert.notEqual(
    remoteMcpApprovalKey({ ...base, path: `/api/company/tasks/${COMPANY}/requires-human` }),
    key,
  );
  assert.notEqual(remoteMcpApprovalKey({ ...base, method: "PATCH" }), key);
  assert.notEqual(
    remoteMcpApprovalKey({ ...base, companyId: "22222222-2222-4222-8222-222222222222" }),
    key,
  );
  assert.equal(
    remoteMcpApprovalKey({ ...base, body: { b: 1, a: { d: 2, c: 3 } } }),
    remoteMcpApprovalKey({ ...base, body: { a: { c: 3, d: 2 }, b: 1 } }),
    "key order does not matter",
  );
});
