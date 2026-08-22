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

test("client sends principal identity only to the configured origin and exact company scope", async () => {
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
  await tools.company_os_get_company({ company_id: "company-2" });
  await tools.company_os_get_company({ company_id: "company-1" });
  await tools.company_os_record_task_decision({
    task_id: "task-1",
    decision_mode: "blocked",
    confirm: true,
  });

  assert.equal(requests[0].headers["x-hsm-principal-token"], undefined);
  assert.equal(requests[1].headers["x-hsm-principal-token"], undefined);
  assert.equal(requests[2].headers["x-hsm-principal-token"], undefined);
  assert.equal(requests[3].headers["x-hsm-principal-token"], "principal-secret");
  assert.equal(requests[4].headers["x-hsm-principal-token"], "principal-secret");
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

  await tools.company_os_list_tasks({ limit: 500, offset: 500 });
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
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/tasks?limit=500&offset=500",
  );
  assert.equal(
    requests[1].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/tasks/22222222-2222-2222-2222-222222222222/events?after_seq=4&limit=25",
  );
  assert.equal(
    requests[2].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/agent-runs?status=running&limit=10&offset=20",
  );
  assert.equal(
    requests[3].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/agent-runs/33333333-3333-3333-3333-333333333333",
  );
  assert.equal(
    requests[4].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/flywheel/projection-health",
  );
  assert.equal(
    requests[5].url,
    "http://company.test/api/company/companies/11111111-1111-1111-1111-111111111111/beads/projection-proofs?limit=50&cursor=cursor-page-1",
  );
  assert.equal(
    requests[6].url,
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
