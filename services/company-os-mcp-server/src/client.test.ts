import assert from "node:assert/strict";
import { test } from "node:test";

import {
  ApprovalRequiredError,
  CompanyOsMcpApiError,
  CompanyOsMcpClient,
  composeDelegationDirective,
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function bodyRecord(request: RecordedRequest): Record<string, unknown> {
  if (!isRecord(request.body)) throw new Error("recorded request body was not an object");
  return request.body;
}

function nestedRecord(value: Record<string, unknown>, key: string): Record<string, unknown> {
  const nested = value[key];
  if (!isRecord(nested)) throw new Error(`recorded request field ${key} was not an object`);
  return nested;
}

test("resolveConfig normalizes API base, token, default company, actor, and approval mode", () => {
  const config = resolveConfig({
    HSM_COMPANY_API_BASE: "http://127.0.0.1:3847/",
    HSM_COMPANY_API_BEARER_TOKEN: "secret-token",
    HSM_COMPANY_PRINCIPAL_TOKEN: "principal-secret",
    HSM_COMPANY_ID: "company-1",
    HSM_COMPANY_TASK_ACTOR: "operator-a",
    HSM_COMPANY_MCP_APPROVAL_MODE: "strict",
  });

  assert.equal(config.apiBase, "http://127.0.0.1:3847");
  assert.equal(config.bearerToken, "secret-token");
  assert.equal(config.principalToken, "principal-secret");
  assert.equal(config.principalCompanyId, "company-1");
  assert.equal(config.defaultCompanyId, "company-1");
  assert.equal(config.actor, "operator-a");
  assert.equal(config.approvalMode, "strict");
});

test("tenant-bound tools refuse a different company before making a request", async () => {
  const { fetchImpl, requests } = mockFetch({ company: { id: "company-2" } });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    bearerToken: "service-token",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  assert.throws(
    () => tools.company_os_get_company({ company_id: "company-2" }),
    /bound to company-1/,
  );
  assert.equal(requests.length, 0);
});

test("resolved context uses the authenticated company API and refuses a mismatched tenant", async () => {
  const context = { company_id: "company-1", actor_role: "worker", text: "permitted", max_tokens: 512 };
  const { fetchImpl, requests } = mockFetch(context);
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    bearerToken: "service-token",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  const result = await tools.company_os_resolve_context({
    task_id: "task-1", query: "quarterly margin & tax", phase: "review",
  });

  assert.deepEqual(result, context);
  assert.equal(requests.length, 1);
  const url = new URL(requests[0].url);
  assert.equal(url.pathname, "/api/company/companies/company-1/context/resolve");
  assert.equal(url.searchParams.get("task_id"), "task-1");
  assert.equal(url.searchParams.get("query"), "quarterly margin & tax");
  assert.equal(url.searchParams.get("phase"), "review");
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[0].headers["x-hsm-principal-company-id"], "company-1");

  assert.throws(
    () => tools.company_os_resolve_context({ company_id: "company-2", query: "sensitive" }),
    /bound to company-1/,
  );
  assert.equal(requests.length, 1, "a cross-company request never reaches HTTP");
});

test("CLI proxy requests carry the saved session company and refuse another tenant", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const client = new CompanyOsMcpClient({
    apiBase: "https://console.example/api/cli-proxy",
    bearerToken: "cli-access",
    principalToken: "cli-access",
    principalCompanyId: "company-1",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  await client.get("/api/company/companies/company-1/mcp/connectors");
  await client.get("/api/company/health");
  assert.equal(requests.length, 2);
  assert.equal(requests[0].headers["x-hsm-principal-company-id"], "company-1");
  assert.equal(requests[1].headers["x-hsm-principal-company-id"], "company-1");
  await assert.rejects(
    () => client.get("/api/company/companies/company-2/mcp/connectors"),
    /bound to company-1/,
  );
  assert.equal(requests.length, 2);
});

test("trace query uses the company-scoped API boundary and never calls OpenSearch directly", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.trace_query.v1",
    rows: [{ traceId: "abc" }],
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  const result = await tools.company_os_trace_query({
    statement: "source=otel-v1-apm-span-* | head 5",
    limit: 5,
  });

  assert.deepEqual(result, {
    schema: "hsm.company_os.trace_query.v1",
    rows: [{ traceId: "abc" }],
  });
  assert.equal(requests.length, 1);
  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/traces/query");
  assert.deepEqual(requests[0].body, {
    statement: "source=otel-v1-apm-span-* | head 5",
    limit: 5,
  });
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
});

test("run-event queries forward an inclusive child-report sequence bound", async () => {
  const { fetchImpl, requests } = mockFetch({
    run_id: "run-1",
    high_water_seq: 15,
    events: [{ event_seq: 12 }, { event_seq: 15 }],
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  const result = await tools.company_os_list_run_events({
    run_id: "run-1",
    after_seq: 11,
    through_seq: 15,
    limit: 2,
  });

  assert.deepEqual(result, {
    run_id: "run-1",
    high_water_seq: 15,
    events: [{ event_seq: 12 }, { event_seq: 15 }],
  });
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/execution-events?after_seq=11&through_seq=15&limit=2",
  );
});

test("instance send needs confirmation and posts the addressed message", async () => {
  const { fetchImpl, requests } = mockFetch({ status: "delivered", transport: "instance" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    approvalMode: "strict",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  const params = { to: "instance:specter", body: "Ship the digest.", idempotency_key: "k1" };
  assert.throws(() => tools.company_os_instance_send({ ...params, confirm: false }), ApprovalRequiredError);
  assert.equal(requests.length, 0, "an unconfirmed send makes no request");
  await tools.company_os_instance_send({ ...params, confirm: true });
  assert.equal(requests.length, 1);
  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/instance/send");
  assert.deepEqual(requests[0].body, {
    to: "instance:specter",
    body: "Ship the digest.",
    subject: null,
    idempotency_key: "k1",
  });
});

test("instance views read events and journal by agent", async () => {
  const { fetchImpl, requests } = mockFetch({ items: [], next_before: null });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  await tools.company_os_instance_events({ agent: "specter", limit: 5 });
  await tools.company_os_instance_journal({ agent: "spec ter", before: "2026-10-13T00:00:00Z" });
  assert.deepEqual(
    requests.map((request) => [request.method, request.url]),
    [
      ["GET", "http://company.test/api/company/companies/company-1/instance/agents/specter/events?limit=5"],
      [
        "GET",
        "http://company.test/api/company/companies/company-1/instance/agents/spec%20ter/journal?before=2026-10-13T00%3A00%3A00Z",
      ],
    ],
  );
});

test("tenant-bound company discovery returns only the verified company", async () => {
  const company = { id: "company-1", display_name: "Gestion Velora" };
  const { fetchImpl, requests } = mockFetch({ company });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    bearerToken: "service-token",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  assert.deepEqual(await tools.company_os_list_companies(), { companies: [company] });
  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1");
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[0].headers["x-hsm-principal-company-id"], "company-1");
});

test("dashboard serialization puts the real service identity before large projections", async () => {
  const dashboard = {
    active_agents: [],
    company_id: "company-1",
    recent_completions: Array.from({ length: 20 }, (_, index) => ({
      id: `task-${index}`,
      title: "x".repeat(120),
    })),
    service: "company-os",
    stuck_tasks: 0,
  };
  const { fetchImpl } = mockFetch(dashboard);
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      fetchImpl,
    }),
  );

  const result = await tools.company_os_dashboard({ company_id: "company-1" });
  const serialized = JSON.stringify(result);

  assert.equal(Object.keys(result as Record<string, unknown>)[0], "service");
  assert.match(serialized.slice(0, 64), /^\{"service":"company-os"/);
  assert.deepEqual(result, dashboard);
});

test("client sends principal identity to bound company routes but not global health", async () => {
  const { fetchImpl, requests } = mockFetch({ company: { id: "company-1" } });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  await tools.company_os_health();
  await tools.company_os_list_companies();
  await tools.company_os_get_company({ company_id: "company-1" });
  await tools.company_os_record_task_decision({
    task_id: "task-1",
    decision_mode: "blocked",
    confirm: true,
  });

  assert.equal(requests[0].headers["x-hsm-principal-token"], undefined);
  assert.equal(requests[1].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[2].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[3].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests.every((request) => new URL(request.url).origin === "http://company.test"), true);
});

test("client strips injected principal headers and refuses redirect forwarding", async () => {
  const requests: Array<{ url: string; init?: RequestInit }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    requests.push({ url: input.toString(), init });
    return new Response(JSON.stringify({ ok: true }), {
      headers: { "Content-Type": "application/json" },
    });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });

  await client.get("/api/company/companies/company-2", {
    headers: { "x-hsm-principal-token": "caller-injected" },
    principalCompanyId: "company-2",
  });
  await client.get("/api/company/companies/company-2", {
    principalCompanyId: "company-1",
  });
  await client.get("https://other.test/api/company/companies/company-1", {
    principalCompanyId: "company-1",
  });

  const headers = new Headers(requests[0].init?.headers);
  assert.equal(headers.get("x-hsm-principal-token"), null);
  assert.equal(requests[0].init?.redirect, "error");
  assert.equal(new Headers(requests[1].init?.headers).get("x-hsm-principal-token"), null);
  assert.equal(new URL(requests[2].url).origin, "http://company.test");
  assert.equal(new Headers(requests[2].init?.headers).get("x-hsm-principal-token"), null);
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

test("successful Company OS requests increment the round-trip counter", async () => {
  const { fetchImpl } = mockFetch({ ok: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  assert.equal(client.getSuccessfulCompanyOsRoundTripCount(), 0);
  await client.get("/api/company/health");
  assert.equal(client.getSuccessfulCompanyOsRoundTripCount(), 1);
});

test("failed API requests and readiness observations do not increment the round-trip counter", async () => {
  const requests: RecordedRequest[] = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const url = input.toString();
    requests.push({
      url,
      method: init?.method ?? "GET",
      headers: Object.fromEntries(new Headers(init?.headers).entries()),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    const failed = url.endsWith("/api/company/health");
    return new Response(JSON.stringify(failed ? { error: "unavailable" } : { accepted: true }), {
      status: failed ? 503 : 200,
      headers: { "Content-Type": "application/json" },
    });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  await assert.rejects(() => client.get("/api/company/health"), CompanyOsMcpApiError);
  assert.equal(client.getSuccessfulCompanyOsRoundTripCount(), 0);
  await client.recordMcpClientReadinessObservation({
    companyId: "company-1",
    instanceId: "00000000-0000-0000-0000-000000000001",
    operation: "company_os_get_company",
    idempotencyKey: "mcp-00000000-0000-0000-0000-000000000002",
    observedAt: "2026-08-26T12:00:00.000Z",
  });
  assert.equal(client.getSuccessfulCompanyOsRoundTripCount(), 0);
  assert.deepEqual(requests[1].body, {
    kind: "mcp_client",
    status: "ready",
    observed_at: "2026-08-26T12:00:00.000Z",
    idempotency_key: "mcp-00000000-0000-0000-0000-000000000002",
    instance_id: "00000000-0000-0000-0000-000000000001",
    protocol: "mcp_stdio",
    operation: "company_os_get_company",
  });
});

test("runtime control adapter preserves typed operation, capability, and idempotency", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.runtime_control.v1",
    accepted: false,
    status: "refused",
    error_code: "unsupported_operation",
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    actor: "operator-a",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  await tools.company_os_runtime_control({
    run_id: "00000000-0000-0000-0000-000000000001",
    operation: "interrupt",
    idempotency_key: "interrupt-1",
    request_id: "00000000-0000-0000-0000-000000000002",
    confirm: true,
  });

  assert.equal(requests[0].method, "POST");
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/agent-runs/00000000-0000-0000-0000-000000000001/control",
  );
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  const body = bodyRecord(requests[0]);
  assert.deepEqual(body["operation"], "interrupt");
  assert.deepEqual(body["idempotency_key"], "interrupt-1");
  assert.deepEqual(nestedRecord(body, "principal"), {
    subject: "operator-a",
    authority: "company_os_mcp",
    capability: "run:interrupt",
  });
  assert.equal(nestedRecord(body, "authentication")["scheme"], "verified_mutation_admission");
});

test("stream rule intervention is an explicitly confirmed typed runtime control", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.runtime_control.v1",
    accepted: true,
    status: "applied",
    payload: { rule_revision: 1 },
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    actor: "operator-a",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  const input = {
    run_id: "00000000-0000-0000-0000-000000000001",
    operation: "intervene_rules" as const,
    idempotency_key: "rules-1",
    payload: {
      schema: "hsm.company_os.stream_rule_intervention.v1",
      mode: "append",
      expected_revision: 0,
      rules: ["Do not call network tools."],
      reason: "Network authority was revoked.",
    },
  };

  await assert.rejects(
    async () => tools.company_os_runtime_control(input),
    ApprovalRequiredError,
  );
  assert.equal(requests.length, 0);

  await tools.company_os_runtime_control({ ...input, confirm: true });
  const body = bodyRecord(requests[0]);
  assert.equal(body["operation"], "intervene_rules");
  assert.equal(nestedRecord(body, "principal")["capability"], "run:rule_intervention");
  assert.deepEqual(body["payload"], input.payload);
});

test("runtime control adapter requires confirmation for effectful operations", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  await assert.rejects(
    async () =>
      tools.company_os_runtime_control({
        run_id: "00000000-0000-0000-0000-000000000001",
        operation: "set_model",
        idempotency_key: "model-1",
      }),
    ApprovalRequiredError,
  );
  assert.equal(requests.length, 0);
});

test("permission preview is read-only and maps to the permission-read capability", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.runtime_control.v1",
    accepted: true,
    status: "completed",
    payload: { decision: "awaiting_approval" },
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    actor: "operator-a",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  await tools.company_os_runtime_control({
    run_id: "00000000-0000-0000-0000-000000000001",
    operation: "permission_preview",
    idempotency_key: "permission-preview-1",
    payload: { tool_name: "company_os_health", input: {} },
  });

  const body = bodyRecord(requests[0]);
  assert.equal(body["operation"], "permission_preview");
  assert.equal(nestedRecord(body, "principal")["capability"], "run:permission_read");
});

test("tool detach controls carry the call id and map to the tool-detach capability", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.runtime_control.v1",
    accepted: true,
    status: "requested",
    payload: { effect: "tool_call_detach_requested", call_id: "call-1" },
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    actor: "operator-a",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  await assert.rejects(
    async () =>
      tools.company_os_runtime_control({
        run_id: "00000000-0000-0000-0000-000000000001",
        operation: "detach_tool_call",
        idempotency_key: "detach-1",
        payload: { call_id: "call-1", reason: "slow" },
      }),
    ApprovalRequiredError,
  );
  assert.equal(requests.length, 0, "detaching a tool call is an effect and needs confirmation");

  await tools.company_os_runtime_control({
    run_id: "00000000-0000-0000-0000-000000000001",
    operation: "undetach_tool_call",
    idempotency_key: "undetach-1",
    payload: { call_id: "call-1" },
    confirm: true,
  });
  const body = bodyRecord(requests[0]);
  assert.equal(body["operation"], "undetach_tool_call");
  assert.equal(nestedRecord(body, "principal")["capability"], "run:tool_detach");
  assert.equal(nestedRecord(body, "payload")["call_id"], "call-1");
});

test("MCP lifecycle adapters keep connector reads redacted and mutations explicitly confirmed", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.mcp_lifecycle.v1" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  await tools.company_os_mcp_connectors({});
  await tools.company_os_mcp_resources({ connector_id: "github" });
  await tools.company_os_mcp_lifecycle({ connector_id: "github", action: "disable", confirm: true });
  await tools.company_os_mcp_elicitation({ connector_id: "github", response: { answer: "yes" }, confirm: true });
  assert.deepEqual(
    requests.map((request) => `${request.method} ${request.url}`),
    [
      "GET http://company.test/api/company/companies/company-1/mcp/connectors",
      "GET http://company.test/api/company/companies/company-1/mcp/connectors/github/resources",
      "POST http://company.test/api/company/companies/company-1/mcp/connectors/github/lifecycle",
      "POST http://company.test/api/company/companies/company-1/mcp/connectors/github/elicitation",
    ],
  );
  assert.equal(requests[2].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal((requests[2].body as Record<string, unknown>).action, "disable");
});

test("operator vocabulary is a read-only server-authored contract", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.operator_vocabulary.v1",
    version: 1,
    verbs: [{ verb: "ps", disposition: "read_only" }],
  });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });

  const tools = createCompanyOsToolHandlers(client);
  const vocabulary = await tools.company_os_operator_vocabulary();

  assert.deepEqual(vocabulary, {
    schema: "hsm.company_os.operator_vocabulary.v1",
    version: 1,
    verbs: [{ verb: "ps", disposition: "read_only" }],
  });
  assert.equal(requests[0].method, "GET");
  assert.equal(requests[0].url, "http://company.test/api/company/operator-vocabulary");
  assert.equal(requests[0].headers["x-hsm-principal-token"], undefined);
  assert.equal(requests[0].body, undefined);
});

test("operator utility aliases return the server-authored canonical route map", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.operator_utilities.v1",
    version: 1,
    utilities: [{ utility: "doctor", route: "/api/company/health" }],
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", fetchImpl });
  const result = await createCompanyOsToolHandlers(client).company_os_operator_utilities();
  assert.deepEqual(result, {
    schema: "hsm.company_os.operator_utilities.v1",
    version: 1,
    utilities: [{ utility: "doctor", route: "/api/company/health" }],
  });
  assert.equal(requests[0].url, "http://company.test/api/company/operator-utilities");
});

test("operator utility handler reads one canonical utility projection", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.operator_utility.v1",
    utility: "context",
    read_only: true,
    payload: { run_id: "run-1", context_digest: "sha256:context" },
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", fetchImpl });
  const result = await createCompanyOsToolHandlers(client).company_os_operator_utility({
    company_id: "company-1",
    utility: "context",
    run_id: "run-1",
  });
  assert.equal((result as { utility: string }).utility, "context");
  assert.match(requests[0].url, /\/api\/company\/companies\/company-1\/operator\/context\?run_id=run-1/);
});

test("run story adapter returns the server-authoritative inspect/what projection", async () => {
  const story = {
    schema: "hsm.company_os.run_story.v1",
    run: { id: "run-1", status: "success", terminal: true },
    legal_actions: [{ id: "inspect" }],
  };
  const { fetchImpl, requests } = mockFetch(story);
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });

  const tools = createCompanyOsToolHandlers(client);
  const result = await tools.company_os_run_story({ run_id: "run-1" });

  assert.deepEqual(result, story);
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
  );
  assert.equal(requests[0].method, "GET");
  assert.equal(requests[0].body, undefined);
});

test("Surface adapters keep reads tenant-scoped and publish with optimistic revision", async () => {
  const { fetchImpl, requests } = mockFetch({ id: "surface-1", revision: 2 });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    approvalMode: "permissive",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  await tools.company_os_list_run_surfaces({ run_id: "run-1" });
  await tools.company_os_publish_surface({
    run_id: "run-1",
    surface_id: "surface-1",
    expected_revision: 1,
    idempotency_key: "surface-revision-2",
    content: { schema: "hsm.company_os.surface.v0", runId: "run-1", title: "Review" },
  });
  assert.equal(requests[0].method, "GET");
  assert.match(requests[0].url, /\/surfaces\?runId=run-1&limit=50$/);
  assert.equal(requests[1].method, "PUT");
  assert.match(requests[1].url, /\/surfaces\/surface-1$/);
  assert.deepEqual(requests[1].body, {
    idempotencyKey: "surface-revision-2",
    expectedRevision: 1,
    content: { schema: "hsm.company_os.surface.v0", runId: "run-1", title: "Review" },
  });
});

test("frame evidence adapters preserve exact timeline, diff, and preview routes", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.workflow_frame_operation_preview.v1" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  await tools.company_os_workflow_frame_timeline({ run_id: "run-1" });
  await tools.company_os_workflow_frame_diff({
    run_id: "run-1",
    from_frame_id: "frame-a",
    to_frame_id: "frame-b",
  });
  await tools.company_os_workflow_frame_operation_preview({
    run_id: "run-1",
    frame_id: "frame-a",
    operation: "fork",
  });

  assert.deepEqual(
    requests.map((request) => request.url),
    [
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/timeline",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/diff?from_frame_id=frame-a&to_frame_id=frame-b",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=fork",
    ],
  );
  assert.ok(requests.every((request) => request.method === "GET"));
  assert.ok(requests.every((request) => request.body === undefined));
});

test("short operator aliases reuse the canonical read routes", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.run_story.v1" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  await tools.company_os_ps({ status: "running", limit: 10 });
  await tools.company_os_inspect({ run_id: "run-1" });
  await tools.company_os_what({ run_id: "run-1" });
  await tools.company_os_why({ run_id: "run-1" });
  await tools.company_os_timeline({ run_id: "run-1" });
  await tools.company_os_diff({ run_id: "run-1", from_frame_id: "frame-a", to_frame_id: "frame-b" });
  await tools.company_os_preview({ run_id: "run-1", frame_id: "frame-a", operation: "replay" });
  await tools.company_os_rewind({ run_id: "run-1", frame_id: "frame-a" });
  await tools.company_os_replay({ run_id: "run-1", frame_id: "frame-a" });

  assert.deepEqual(
    requests.map((request) => request.url),
    [
      "http://company.test/api/company/companies/company-1/agent-runs?status=running&limit=10",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/story",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/timeline",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/diff?from_frame_id=frame-a&to_frame_id=frame-b",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=replay",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=rewind",
      "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-a/operations/preview?operation=replay",
    ],
  );
  assert.ok(requests.every((request) => request.method === "GET"));
  assert.ok(requests.every((request) => request.body === undefined));
});

test("steer alias uses the governed live-run route and strict confirmation", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.run_steer.v1", delivered: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  const params = { run_id: "run-1", text: "use the approved fallback", confirm: false };
  assert.throws(() => tools.company_os_steer(params), ApprovalRequiredError);
  await tools.company_os_steer({ ...params, confirm: true });
  assert.equal(requests.length, 1);
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/runs/run-1/steer",
  );
  assert.equal(requests[0].method, "POST");
  assert.deepEqual(requests[0].body, { text: "use the approved fallback" });
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
});

test("governed subagent delegation requires confirmation and dispatches the server-owned child", async () => {
  const responses = [
    {
      spawn_id: "spawn-1",
      child_task_id: "task-child",
      parent_run_id: "run-parent",
      role: "reviewer",
    },
    {
      run_id: "run-child",
      run_capability_grant: {
        claims: { run_id: "run-child", delegable: false },
      },
    },
  ];
  const requests: RecordedRequest[] = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const headers = new Headers(init?.headers);
    requests.push({
      url: input.toString(),
      method: init?.method ?? "GET",
      headers: Object.fromEntries(headers.entries()),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify(responses.shift()), {
      headers: { "Content-Type": "application/json" },
    });
  };
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      fetchImpl,
    }),
  );
  const params = {
    parent_run_id: "run-parent",
    role: "reviewer" as const,
    directive: "Review the focused patch and report ranked findings.",
    spawn_key: `sha256:${"a".repeat(64)}`,
  };

  assert.throws(() => tools.company_os_delegate_subagent(params), ApprovalRequiredError);
  const result = await tools.company_os_delegate_subagent({ ...params, confirm: true });

  assert.equal(requests.length, 2);
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/runs/run-parent/subagents",
  );
  assert.deepEqual(requests[0].body, {
    role: "reviewer",
    directive: params.directive,
    spawn_key: params.spawn_key,
    confirm: true,
  });
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/companies/company-1/subagent-spawns/spawn-1/execute",
  );
  assert.deepEqual(requests[1].body, { resume_if_stale: false });
  assert.deepEqual(result, {
    spawn: {
      spawn_id: "spawn-1",
      child_task_id: "task-child",
      parent_run_id: "run-parent",
      role: "reviewer",
    },
    dispatch: {
      run_id: "run-child",
      run_capability_grant: {
        claims: { run_id: "run-child", delegable: false },
      },
    },
  });
});

test("governed successor and Gate adapters require confirmation and preserve proof inputs", async () => {
  const { fetchImpl, requests } = mockFetch({ schema: "hsm.company_os.run_fork_gate_selection.v1" });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  const branchParams = {
    run_id: "run-1",
    frame_id: "frame-1",
    source_checkpoint_id: "checkpoint-1",
    branches: [
      { label: "primary", workspace_slug: "workspace-primary", budget_scope: "fork/primary" },
      { label: "alternate", workspace_slug: "workspace-alternate", budget_scope: "fork/alternate" },
    ],
  };

  assert.throws(
    () => tools.company_os_prepare_successor_fork(branchParams),
    ApprovalRequiredError,
  );
  await tools.company_os_prepare_successor_fork({ ...branchParams, confirm: true });
  await tools.company_os_select_run_fork_winner({
    fork_id: "fork-1",
    winner_branch_id: "branch-1",
    rationale: "The branch has settled evidence and the required review outcome.",
    confirm: true,
  });

  assert.deepEqual(requests.map((request) => request.method), ["POST", "POST"]);
  assert.deepEqual(requests.map((request) => request.url), [
    "http://company.test/api/company/companies/company-1/agent-runs/run-1/workflow-frames/frame-1/successor/prepare",
    "http://company.test/api/company/companies/company-1/run-forks/fork-1/select",
  ]);
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[1].headers["x-hsm-principal-token"], "principal-secret");
  assert.deepEqual(requests[0].body, {
    source_checkpoint_id: "checkpoint-1",
    branches: branchParams.branches,
  });
  assert.deepEqual(requests[1].body, {
    winner_branch_id: "branch-1",
    rationale: "The branch has settled evidence and the required review outcome.",
  });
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

test("lifecycle proof handlers use company-scoped paginated evidence routes", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "11111111-1111-1111-1111-111111111111",
      fetchImpl,
    }),
  );

  await tools.company_os_list_task_events({
    task_id: "22222222-2222-2222-2222-222222222222",
    after_seq: 4,
    limit: 25,
  });
  await tools.company_os_list_agent_runs({ status: "running", limit: 10, offset: 20 });
  await tools.company_os_get_agent_run({ run_id: "33333333-3333-3333-3333-333333333333" });
  await tools.company_os_projection_health({});
  await tools.company_os_list_beads_projection_proofs({ limit: 50, cursor: "cursor-page-1" });
  await tools.company_os_list_recovery_executions({
    status: "executing",
    proposal_task_id: "44444444-4444-4444-4444-444444444444",
    limit: 5,
  });

  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/tasks/22222222-2222-2222-2222-222222222222/events?after_seq=4&limit=25",
  );
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/agent-runs?status=running&limit=10&offset=20",
  );
  assert.equal(
    requests[2].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/agent-runs/33333333-3333-3333-3333-333333333333",
  );
  assert.equal(
    requests[3].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/flywheel/projection-health",
  );
  assert.equal(
    requests[4].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/beads/projection-proofs?limit=50&cursor=cursor-page-1",
  );
  assert.equal(
    requests[5].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/recovery-executions?status=executing&proposal_task_id=44444444-4444-4444-4444-444444444444&limit=5",
  );
});

test("Beads outbox proof handlers expose operation lists and immutable attempt detail", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "11111111-1111-1111-1111-111111111111",
      fetchImpl,
    }),
  );
  await tools.company_os_list_beads_outbox({ status: "applied", operation: "close", limit: 25 });
  await tools.company_os_get_beads_outbox_operation({
    operation_id: "22222222-2222-2222-2222-222222222222",
  });
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/beads/outbox?status=applied&operation=close&limit=25",
  );
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/beads/outbox/22222222-2222-2222-2222-222222222222",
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

test("governed task creation requires confirmation and preserves proof metadata", async () => {
  const { fetchImpl, requests } = mockFetch({ task: { id: "task-proof" } });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      actor: "proof-operator",
      fetchImpl,
    }),
  );
  assert.throws(
    () => tools.company_os_create_task({ title: "Lifecycle proof" }),
    ApprovalRequiredError,
  );
  await tools.company_os_create_task({
    title: "Lifecycle proof",
    source: "mcp-proof",
    source_ref: "proof-1",
    dedupe_keys: ["mcp-proof:proof-1"],
    capability_refs: [{ kind: "tool", ref: "proof.noop" }],
    confirm: true,
  });
  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/tasks");
  assert.deepEqual(requests[0].body, {
    title: "Lifecycle proof",
    actor: "proof-operator",
    source: "mcp-proof",
    source_ref: "proof-1",
    dedupe_keys: ["mcp-proof:proof-1"],
    capability_refs: [{ kind: "tool", ref: "proof.noop" }],
  });
});

test("governed task execution forwards the caller-stable idempotency key", async () => {
  const { fetchImpl, requests } = mockFetch({ started: true, run_id: "run-1" });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      actor: "proof-operator",
      fetchImpl,
    }),
  );

  await tools.company_os_execute_task({
    task_id: "task-proof",
    prompt: "Inspect the governed workspace.",
    idempotency_key: "execute:task-proof:attempt-1",
    confirm: true,
  });

  assert.equal(
    requests[0].url,
    "http://company.test/api/company/tasks/task-proof/execute-worker",
  );
  assert.equal(requests[0].headers["idempotency-key"], "execute:task-proof:attempt-1");
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.deepEqual(requests[0].body, {
    actor: "proof-operator",
    prompt: "Inspect the governed workspace.",
    resume_if_stale: false,
  });
});

test("governed command dispatch posts references only and labels the MCP surface", async () => {
  const { fetchImpl, requests } = mockFetch({
    schema: "hsm.company_os.command_dispatch.v1",
    status: "succeeded",
    receipt: { execution_id: "exec-1" },
  });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      actor: "proof-operator",
      fetchImpl,
    }),
  );

  await tools.company_os_dispatch_command({
    operation: " company_os.pack.validate ",
    args: ["packs/example"],
    idempotency_key: "dispatch:validate:1",
    approval_id: "5b1e3a7c-1111-4222-8333-444455556666",
    confirm: true,
  });

  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/commands/dispatch",
  );
  assert.equal(requests[0].headers["idempotency-key"], "dispatch:validate:1");
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.deepEqual(requests[0].body, {
    operation: "company_os.pack.validate",
    args: ["packs/example"],
    surface: "mcp",
    idempotency_key: "dispatch:validate:1",
    approval_id: "5b1e3a7c-1111-4222-8333-444455556666",
  });
});

test("governed command dispatch refuses an empty operation before any request", async () => {
  const { fetchImpl, requests } = mockFetch({});
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      approvalMode: "permissive",
      fetchImpl,
    }),
  );
  assert.throws(
    () => tools.company_os_dispatch_command({ operation: "   ", confirm: true }),
    /operation is required/,
  );
  assert.equal(requests.length, 0);
});

test("default MCP task execution omits the generic actor claim while preserving principal binding", async () => {
  const { fetchImpl, requests } = mockFetch({ started: true, run_id: "run-1" });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      actor: "mcp",
      fetchImpl,
    }),
  );

  await tools.company_os_execute_task({
    task_id: "task-proof",
    prompt: "Inspect the governed workspace.",
    idempotency_key: "execute:task-proof:attempt-1",
    confirm: true,
  });

  assert.equal(requests[0].headers["idempotency-key"], "execute:task-proof:attempt-1");
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[0].headers["x-hsm-principal-company-id"], "company-1");
  assert.deepEqual(requests[0].body, {
    prompt: "Inspect the governed workspace.",
    resume_if_stale: false,
  });
});

test("Codex host model binding is forwarded without changing principal headers", async () => {
  const { fetchImpl, requests } = mockFetch({ started: true, run_id: "run-1" });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      actor: "operator-a",
      fetchImpl,
    }),
  );
  const hostModelBinding = {
    schema: "hsm.company_os.host_model_binding.v1",
    provider: "codex",
    model: "gpt-5.6-luna",
    effective_model: "gpt-5.6-luna",
    source: "codex_host",
    attestation: { authority: "codex", reference: "sha256:host-attestation" },
    fallback_policy: "deny",
  };

  await tools.company_os_execute_task({
    company_id: "company-1",
    task_id: "task-proof",
    backend: "vendor_cli:codex",
    host_model_binding: hostModelBinding,
    idempotency_key: "execute:task-proof:codex-host-1",
    confirm: true,
  });

  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[0].headers["x-hsm-principal-company-id"], "company-1");
  assert.deepEqual(requests[0].body, {
    actor: "operator-a",
    backend: "vendor_cli:codex",
    host_model_binding: hostModelBinding,
    resume_if_stale: false,
  });
});

test("task evidence recording requires confirmation and binds verification to the canonical company task", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true, context_notes: [] });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      actor: "mcp-operator",
      fetchImpl,
    }),
  );

  assert.throws(
    () =>
      tools.company_os_append_task_evidence({
        company_id: "company-1",
        task_id: "task-1",
        summary: "Catalog action applied and verified.",
        operation_id: "catalog-execution-7",
        verification: { event_seq: 42, resulting_state: "applied" },
      }),
    ApprovalRequiredError,
  );

  await tools.company_os_append_task_evidence({
    company_id: "company-1",
    task_id: "task-1",
    summary: "Catalog action applied and verified.",
    operation_id: "catalog-execution-7",
    verification: { event_seq: 42, resulting_state: "applied" },
    confirm: true,
  });

  assert.equal(requests.length, 1);
  assert.equal(requests[0].url, "http://company.test/api/company/tasks/task-1/stigmergic-note");
  assert.equal(requests[0].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[0].headers["x-hsm-principal-company-id"], "company-1");
  assert.deepEqual(requests[0].body, {
    text: "Catalog action applied and verified.",
    actor: "mcp-operator",
    meta: {
      kind: "mcp_operation_evidence",
      operation_id: "catalog-execution-7",
      verification: { event_seq: 42, resulting_state: "applied" },
    },
  });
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

test("phone and CRM mutations all require explicit confirmation in strict mode", () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl }),
  );

  const calls = [
    () => tools.company_os_upsert_customer({ external_ref: "vc:caller:1", name: "Marie" }),
    () =>
      tools.company_os_create_customer_request({
        source_ref: "call-1",
        title: "Kitchen leak",
        evidence_refs: ["call-1#00:01:22-00:01:31"],
      }),
    () => tools.company_os_promote_customer_request_to_task({ request_id: "request-1" }),
    () =>
      tools.company_os_ingest_email_operator_item({
        mailbox: "operations@example.test",
        from_address: "marie@example.test",
        subject: "Call follow-up",
        call_summary: "Marie reported a kitchen leak.",
      }),
    () => tools.company_os_propose_email_reply({ item_id: "item-1", suggested_reply: "We received your request." }),
  ];

  for (const call of calls) assert.throws(call, ApprovalRequiredError);
  assert.equal(requests.length, 0);
});

test("confirmed customer upsert uses the canonical customer route and Voice Commander metadata", async () => {
  const { fetchImpl, requests } = mockFetch({ customer: { id: "customer-1" } });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl }),
  );

  await tools.company_os_upsert_customer({
    external_ref: "voicecommander:caller:+15145550100",
    name: "Marie Tremblay",
    email: "marie@example.test",
    phone_e164: "+15145550100",
    status: "prospect",
    properties: { preferred_language: "fr-CA" },
    confirm: true,
  });

  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/customers");
  assert.deepEqual(requests[0].body, {
    external_ref: "voicecommander:caller:+15145550100",
    name: "Marie Tremblay",
    email: "marie@example.test",
    status: "prospect",
    properties: {
      preferred_language: "fr-CA",
      phone_e164: "+15145550100",
      source_system: "voicecommander",
    },
  });
});

test("phone customer request forces source=phone, preserves source_ref and evidence, and rejects raw transcripts", async () => {
  const { fetchImpl, requests } = mockFetch({ customer_request: { id: "request-1" } }, 201);
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      defaultCompanyId: "company-1",
      actor: "gestion-velora-phone-agent",
      fetchImpl,
    }),
  );

  await tools.company_os_create_customer_request({
    customer_id: "11111111-1111-4111-8111-111111111111",
    source_ref: "call-123",
    title: "Water leaking beneath kitchen sink",
    summary: "Verified caller report: water is leaking beneath the kitchen sink.",
    request_type: "support",
    priority: 80,
    evidence_refs: ["call-123#00:01:22-00:01:31"],
    intake_meta: { intent: "maintenance.leak", consent: { recording: true } },
    confirm: true,
  });

  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/customer-requests");
  assert.deepEqual(requests[0].body, {
    customer_id: "11111111-1111-4111-8111-111111111111",
    source: "phone",
    source_ref: "call-123",
    title: "Water leaking beneath kitchen sink",
    body: "Verified caller report: water is leaking beneath the kitchen sink.",
    request_type: "support",
    priority: 80,
    evidence: ["call-123#00:01:22-00:01:31"],
    intake_meta: {
      intent: "maintenance.leak",
      consent: { recording: true },
      source_system: "voicecommander",
      transport: "phone",
    },
    created_by: "gestion-velora-phone-agent",
  });

  assert.throws(
    () =>
      tools.company_os_create_customer_request({
        source_ref: "call-unsafe",
        title: "Unsafe handoff",
        evidence_refs: ["call-unsafe#00:00:01-00:00:02"],
        intake_meta: { raw_transcript: "private complete transcript" },
        confirm: true,
      }),
    /reject.*raw transcripts|prohibited phone-call data/i,
  );
  assert.equal(requests.length, 1);
});

test("customer request promotion uses the canonical idempotent task and flat Bead route", async () => {
  const { fetchImpl, requests } = mockFetch({ task_id: "task-1", already_linked: false }, 201);
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", actor: "ops", fetchImpl }),
  );

  await tools.company_os_promote_customer_request_to_task({
    request_id: "22222222-2222-4222-8222-222222222222",
    owner_persona: "maintenance_dispatcher",
    priority: 80,
    confirm: true,
  });

  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/customer-requests/22222222-2222-4222-8222-222222222222/promote-task",
  );
  assert.deepEqual(requests[0].body, {
    owner_persona: "maintenance_dispatcher",
    priority: 80,
    created_by: "ops",
  });
});

test("phone follow-up is ingested as a draft and proposed reply remains pending human approval", async () => {
  const { fetchImpl, requests } = mockFetch({ item: { id: "item-1", status: "pending_approval" } }, 201);
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl }),
  );

  await tools.company_os_ingest_email_operator_item({
    mailbox: "operations@velora.example",
    from_address: "marie@example.test",
    subject: "Follow-up to call call-123",
    call_summary: "Verified summary: kitchen-sink leak; callback requested.",
    message_id: "call-123",
    metadata: { evidence_refs: ["call-123#00:01:22-00:01:31"] },
    confirm: true,
  });
  await tools.company_os_propose_email_reply({
    item_id: "33333333-3333-4333-8333-333333333333",
    suggested_reply: "Bonjour Marie, nous avons bien reçu votre demande.",
    confirm: true,
  });

  assert.equal(requests[0].url, "http://company.test/api/company/companies/company-1/email/operator-queue");
  assert.deepEqual(requests[0].body, {
    mailbox: "operations@velora.example",
    from_address: "marie@example.test",
    subject: "Follow-up to call call-123",
    body_text: "Verified summary: kitchen-sink leak; callback requested.",
    message_id: "call-123",
    metadata: {
      evidence_refs: ["call-123#00:01:22-00:01:31"],
      source: "phone",
      source_system: "voicecommander",
    },
  });
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/email/operator-queue/33333333-3333-4333-8333-333333333333/propose-reply",
  );
  assert.deepEqual(requests[1].body, {
    suggested_reply: "Bonjour Marie, nous avons bien reçu votre demande.",
    agent_name: "voicecommander",
  });
  assert.equal(requests.every((request) => !request.url.includes("/decision")), true);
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

/** A host that accepts only the session's current access token. */
function revokingHost(current: { token: string }) {
  const presented: string[] = [];
  const fetchImpl: typeof fetch = async (_input, init) => {
    const token = new Headers(init?.headers).get("x-hsm-principal-token") ?? "";
    presented.push(token);
    if (token !== current.token) {
      // The host's presented-principal gate (principal_presentation.rs).
      return Response.json(
        { error: "invalid, expired, revoked, or inactive principal token", code: "principal_token_invalid" },
        { status: 401 },
      );
    }
    return Response.json({ ok: true });
  };
  return { fetchImpl, presented };
}

test("a revoked session token is replaced once and the request is retried", async () => {
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const current = { token: "access-2" };
  const { fetchImpl, presented } = revokingHost(current);
  const client = new CompanyOsMcpClient({
    apiBase: "https://console.example/api/cli-proxy",
    bearerToken: "access-1",
    principalToken: "access-1",
    principalCompanyId: companyId,
    defaultCompanyId: companyId,
    fetchImpl,
  });
  const rejected: Array<string | undefined> = [];
  client.reauthorize = async (credentials) => {
    rejected.push(credentials.principalToken);
    return { bearerToken: current.token, principalToken: current.token };
  };

  const [first, second] = await Promise.all([
    client.post(`/api/company/companies/${companyId}/agent-runs`, { renew: true }),
    client.get(`/api/company/companies/${companyId}`),
  ]);
  assert.deepEqual(first, { ok: true });
  assert.deepEqual(second, { ok: true });
  assert.deepEqual(rejected, ["access-1"], "concurrent rejections share one reauthorization");
  assert.deepEqual(presented, ["access-1", "access-1", "access-2", "access-2"]);
  assert.equal(client.principalToken, "access-2");
});

test("a 401 is surfaced when reauthorization has nothing newer", async () => {
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const { fetchImpl, presented } = revokingHost({ token: "never-issued" });
  const client = new CompanyOsMcpClient({
    apiBase: "https://console.example/api/cli-proxy",
    bearerToken: "access-1",
    principalToken: "access-1",
    principalCompanyId: companyId,
    defaultCompanyId: companyId,
    fetchImpl,
  });
  let calls = 0;
  client.reauthorize = async (credentials) => {
    calls += 1;
    return { ...credentials };
  };
  await assert.rejects(
    client.get(`/api/company/companies/${companyId}`),
    (error) => error instanceof CompanyOsMcpApiError && error.status === 401,
  );
  assert.equal(calls, 1);
  assert.deepEqual(presented, ["access-1"], "no retry with the same rejected credential");
});

test("chat history zoom is a principal-scoped read of the companion-history zoom route", async () => {
  const { fetchImpl, requests } = mockFetch({ zoom: { children: [] } });
  const tools = createCompanyOsToolHandlers(
    new CompanyOsMcpClient({
      apiBase: "http://company.test",
      bearerToken: "service-token",
      defaultCompanyId: "company-1",
      principalToken: "principal-secret",
      principalCompanyId: "company-1",
      fetchImpl,
    }),
  );

  await tools.company_os_chat_history_zoom({
    thread_id: "22222222-2222-2222-2222-222222222222",
    start_turn_seq: 1,
    end_turn_seq: 64,
  });
  await tools.company_os_chat_history_zoom({
    thread_id: "22222222-2222-2222-2222-222222222222",
    query: "Dupont",
    limit: 5,
  });
  await tools.company_os_chat_history_zoom({});

  assert.equal(requests.length, 3);
  for (const request of requests) {
    assert.equal(request.method, "GET");
    assert.equal(request.headers["x-hsm-principal-token"], "principal-secret");
    assert.equal(request.headers["x-hsm-principal-company-id"], "company-1");
  }
  assert.equal(
    requests[0].url,
    "http://company.test/api/company/companies/company-1/companion-history/zoom?thread_id=22222222-2222-2222-2222-222222222222&start_turn_seq=1&end_turn_seq=64",
  );
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/companies/company-1/companion-history/zoom?thread_id=22222222-2222-2222-2222-222222222222&query=Dupont&limit=5",
  );
  assert.equal(
    requests[2].url,
    "http://company.test/api/company/companies/company-1/companion-history/zoom",
  );
});

test("a 401 that does not reject the principal token never rotates the shared session", async () => {
  const companyId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  // Host shapes from run_capability_actions.rs and the CLI proxy: the access
  // token is valid, something else about the request was refused.
  const refusals = [
    { error: "run_capability_invalid", message: "run capability grant expired" },
    { error: "run_capability_not_issued", message: "signed grant has no matching server issuance receipt" },
    { error: "run_capability_principal_inactive", message: "invalid principal token for this run role" },
    { error: "A Company OS CLI request must name its company", code: "cli_company_binding_required" },
  ];
  for (const refusal of refusals) {
    const presented: string[] = [];
    const client = new CompanyOsMcpClient({
      apiBase: "https://console.example/api/cli-proxy",
      bearerToken: "access-1",
      principalToken: "access-1",
      principalCompanyId: companyId,
      defaultCompanyId: companyId,
      fetchImpl: async (_input, init) => {
        presented.push(new Headers(init?.headers).get("x-hsm-principal-token") ?? "");
        return Response.json(refusal, { status: 401 });
      },
    });
    client.bindGovernedRunAction({ grant: "grant", signature: "signature", actionId: "action", toolName: "bash" });
    let reauthorizations = 0;
    client.reauthorize = async () => {
      reauthorizations += 1;
      return { bearerToken: "access-2", principalToken: "access-2" };
    };
    await assert.rejects(
      client.post(`/api/company/companies/${companyId}/tools/bash/call`, { args: {} }),
      (error) => error instanceof CompanyOsMcpApiError && error.status === 401 &&
        error.message === `Company OS API error 401: ${refusal.error}` && JSON.stringify(error.body) === JSON.stringify(refusal),
      `${refusal.error} is surfaced unchanged`,
    );
    assert.equal(reauthorizations, 0, `${refusal.error} must not refresh the CLI session`);
    assert.deepEqual(presented, ["access-1"], `${refusal.error} is not retried`);
    assert.equal(client.principalToken, "access-1");
  }
});

test("living-world reads stay on the company world routes and encode definition names", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);

  const inspected = await tools.company_os_world_inspect({ include_guide: true, state_prefix: "sales/" });
  assert.deepEqual(Object.keys(inspected as Record<string, unknown>).sort(), ["guide", "state", "world"]);
  await tools.company_os_world_history({ name: "overdue?", limit: 500 });

  assert.deepEqual(
    requests.map((request) => `${request.method} ${request.url}`),
    [
      "GET http://company.test/api/company/companies/company-1/world",
      "GET http://company.test/api/company/companies/company-1/world/guide",
      "GET http://company.test/api/company/companies/company-1/world/state?prefix=sales%2F",
      "GET http://company.test/api/company/companies/company-1/world/definitions?name=overdue%3F&limit=50",
      "GET http://company.test/api/company/companies/company-1/world/events?name=overdue%3F&limit=200",
    ],
  );
});

test("living-world mutations need confirmation in strict mode and post exact bodies", async () => {
  const { fetchImpl, requests } = mockFetch({ ok: true });
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    defaultCompanyId: "company-1",
    principalToken: "principal-secret",
    principalCompanyId: "company-1",
    approvalMode: "strict",
    fetchImpl,
  });
  const tools = createCompanyOsToolHandlers(client);
  const source = '(defn double [x] (* 2 x))';
  const examples = [{ args: [2], expect: 4 }];

  assert.throws(() => tools.company_os_world_propose({ source, examples }), ApprovalRequiredError);
  assert.throws(() => tools.company_os_world_call({ name: "double", args: [2] }), ApprovalRequiredError);
  assert.throws(() => tools.company_os_world_request({ intent: "double numbers" }), ApprovalRequiredError);
  assert.equal(requests.length, 0, "nothing leaves the process without confirmation");

  await tools.company_os_world_propose({ source, examples, intent: "double numbers", confirm: true });
  await tools.company_os_world_call({ name: "double", args: [2], confirm: true });
  await tools.company_os_world_call({ expression: "(double 3)", confirm: true });
  await tools.company_os_world_call({ name: "double", args: [2], dry_run: true, confirm: true });
  await tools.company_os_world_request({ intent: "double numbers", confirm: true });
  assert.throws(
    () => tools.company_os_world_call({ name: "double", expression: "(double 3)", confirm: true }),
    /either a definition name/,
  );

  assert.deepEqual(
    requests.map((request) => [request.method, request.url.replace("http://company.test/api/company/companies/company-1/world", ""), request.body]),
    [
      ["POST", "/definitions", { source, examples, intent: "double numbers" }],
      ["POST", "/calls", { name: "double", args: [2] }],
      ["POST", "/calls", { expression: "(double 3)" }],
      ["POST", "/calls", { name: "double", args: [2], dry_run: true }],
      ["POST", "/requests", { intent: "double numbers" }],
    ],
  );
});


test("brokered world calls defer strict and bound approval to server world policy", async () => {
  for (const approvalMode of ["strict", "bound"] as const) {
    const { fetchImpl, requests } = mockFetch({ ok: true });
    const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1",
      principalToken: "principal-secret", principalCompanyId: "company-1", approvalMode, fetchImpl });
    client.bindGovernedRunAction({ grant: "signed-grant", signature: "signature", actionId: "action", toolName: "company_os_world_call" });
    const tools = createCompanyOsToolHandlers(client);
    await tools.company_os_world_call({ expression: "(+ 1 2)" });
    await tools.company_os_world_call({ name: "put!", args: ["safe/a", 3], dry_run: true });
    await tools.company_os_world_call({ name: "put!", args: ["safe/a", 3] });
    assert.equal(requests.length, 3);
    assert.deepEqual(requests[1]!.body, { name: "put!", args: ["safe/a", 3], dry_run: true });
    for (const request of requests) {
      assert.equal(request.headers["x-hsm-run-capability-grant"], "signed-grant");
      assert.equal(request.headers["x-hsm-run-tool-name"], "company_os_world_call");
      assert.equal(request.headers["x-hsm-principal-token"], "principal-secret");
    }
    assert.throws(() => tools.company_os_world_propose({ source: "(defn f [] 1)", examples: [] }), ApprovalRequiredError);
    client.bindGovernedRunAction({ grant: "signed-grant", signature: "signature", actionId: "action", toolName: "company_os_world_propose" });
    assert.throws(() => tools.company_os_world_call({ expression: "(+ 1 2)" }), ApprovalRequiredError);
    assert.equal(requests.length, 3, "other actions cannot bypass confirmation");
    if (approvalMode === "bound") {
      await assert.rejects(client.post("/api/company/companies/company-1/world/definitions", {}, { principalCompanyId: "company-1" }), /approval/i);
    }
    client.principalToken = undefined;
    client.bindGovernedRunAction({ grant: "signed-grant", signature: "signature", actionId: "action", toolName: "company_os_world_call" });
    assert.throws(() => tools.company_os_world_call({ expression: "(+ 1 2)" }), ApprovalRequiredError);
    assert.equal(requests.length, 3, "a run grant alone cannot bypass confirmation");
  }
});

test("delegation composes the structured brief fields into labelled directive lines", () => {
  assert.equal(
    composeDelegationDirective({
      directive: " Map how a spawn settles. ",
      scope: "src/company_os/subagent_delegation.rs",
      done_when: "every settlement path with file:line",
      do_not: "  ",
    }),
    "Map how a spawn settles.\nScope: src/company_os/subagent_delegation.rs\nDone when: every settlement path with file:line",
  );
  assert.equal(composeDelegationDirective({ directive: "unchanged" }), "unchanged");
});
