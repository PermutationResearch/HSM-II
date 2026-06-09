import assert from "node:assert/strict";
import { test } from "node:test";

import {
  ApprovalRequiredError,
  CompanyOsMcpClient,
  createCompanyOsToolHandlers,
  resolveConfig,
} from "./client.js";

type RecordedRequest = {
  url: string;
  method: string;
  headers: Record<string, string>;
  body?: unknown;
};

function mockFetch(responseBody: unknown, status = 200) {
  const requests: RecordedRequest[] = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const headers = new Headers(init?.headers);
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      headers: Object.fromEntries(headers.entries()),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify(responseBody), {
      status,
      headers: { "Content-Type": "application/json" },
    });
  };
  return { fetchImpl, requests };
}

test("resolveConfig normalizes API base, token, default company, actor, and approval mode", () => {
  const config = resolveConfig({
    HSM_COMPANY_API_BASE: "http://127.0.0.1:3847/",
    HSM_COMPANY_API_BEARER: "secret-token",
    HSM_COMPANY_ID: "company-1",
    HSM_COMPANY_TASK_ACTOR: "operator-a",
    HSM_COMPANY_MCP_APPROVAL_MODE: "strict",
  });

  assert.equal(config.apiBase, "http://127.0.0.1:3847");
  assert.equal(config.bearerToken, "secret-token");
  assert.equal(config.defaultCompanyId, "company-1");
  assert.equal(config.actor, "operator-a");
  assert.equal(config.approvalMode, "strict");
});

test("client sends bearer auth, query params, and parses JSON", async () => {
  const { fetchImpl, requests } = mockFetch({ tasks: [] });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    bearerToken: "token-1",
    fetchImpl,
  });

  const result = await client.get("/api/company/companies/acme/tasks", {
    query: { state: "open", limit: 5, empty: "", skip: undefined },
  });

  assert.deepEqual(result, { tasks: [] });
  assert.equal(requests[0].method, "GET");
  assert.equal(requests[0].url, "http://company.test/api/company/companies/acme/tasks?state=open&limit=5");
  assert.equal(requests[0].headers.authorization, "Bearer token-1");
});

test("tool handlers use default company id and build memory-search query", async () => {
  const { fetchImpl, requests } = mockFetch({ entries: [{ title: "Policy" }] });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-default",
    fetchImpl,
  });

  const tools = createCompanyOsToolHandlers(client);
  const result = await tools.company_os_search_memory({
    q: "refund policy",
    scope: "shared",
    latest_only: true,
  });

  assert.deepEqual(result, { entries: [{ title: "Policy" }] });
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-default/memory?q=refund+policy&scope=shared&latest_only=true",
  );
});

test("approval guard blocks mutating task decisions without explicit confirmation", async () => {
  const { fetchImpl } = mockFetch({ task: { id: "task-1" } });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    actor: "ops",
    fetchImpl,
  });

  const tools = createCompanyOsToolHandlers(client);

  assert.throws(
    () => {
      tools.company_os_record_task_decision({
        task_id: "task-1",
        decision_mode: "blocked",
        reason: "needs legal review",
      });
    },
    ApprovalRequiredError,
  );
});

test("confirmed task decision posts actor, reason, and idempotency key", async () => {
  const { fetchImpl, requests } = mockFetch({ task: { id: "task-1" }, decision_mode: "blocked" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    actor: "ops",
    fetchImpl,
  });

  const tools = createCompanyOsToolHandlers(client);
  await tools.company_os_record_task_decision({
    task_id: "task-1",
    decision_mode: "blocked",
    reason: "needs legal review",
    idempotency_key: "decision-1",
    confirm: true,
  });

  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].url, "http://company.test/api/company/tasks/task-1/decision");
  assert.equal(requests[0].headers["idempotency-key"], "decision-1");
  assert.deepEqual(requests[0].body, {
    decision_mode: "blocked",
    actor: "ops",
    reason: "needs legal review",
  });
});

test("tool catalog call preserves discover-describe flow and dry-run defaults", async () => {
  const { fetchImpl, requests } = mockFetch({ execution: { status: "success" } }, 201);
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  const tools = createCompanyOsToolHandlers(client);
  await tools.company_os_call_tool({
    tool_key: "bash",
    args: { command: "pwd" },
    discovered_tool_keys: ["bash"],
    described_tool_key: "bash",
  });

  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/tools/bash/call");
  assert.deepEqual(requests[0].body, {
    args: { command: "pwd" },
    flow: {
      discovered_tool_keys: ["bash"],
      described_tool_key: "bash",
      invoked_by: "company-os-mcp-server",
    },
    dry_run: true,
  });
});
