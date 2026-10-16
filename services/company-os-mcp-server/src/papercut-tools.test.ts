import assert from "node:assert/strict";
import test from "node:test";
import { CompanyOsMcpClient } from "./client.js";
import { createCompanyOsMcpServer } from "./tool-definitions.js";

const company = "10000000-0000-4000-8000-000000000001";
const papercut = "10000000-0000-4000-8000-000000000002";
const run = "10000000-0000-4000-8000-000000000003";
const task = "10000000-0000-4000-8000-000000000004";

function fixture(approvalMode: "strict" | "bound" = "strict") {
  const requests: { url: URL; method: string; body: unknown; headers: Headers }[] = [];
  const evidence = { papercut: { id: papercut, occurrence_count: 2 }, total: 2 };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test", defaultCompanyId: company,
    principalCompanyId: company, principalToken: "test-principal", approvalMode,
    fetchImpl: async (input, init) => {
      requests.push({ url: new URL(String(input)), method: init?.method ?? "GET",
        body: init?.body ? JSON.parse(String(init.body)) : undefined, headers: new Headers(init?.headers) });
      return Response.json(evidence);
    },
  });
  const runtime = createCompanyOsMcpServer({ client, loadAuthFiles: false, reloadAuth: () => undefined });
  const invoke = (name: string, input: unknown) => {
    const definition = runtime.toolDefinitions.get(name);
    assert.ok(definition, `${name} must be discoverable by Company OS agents`);
    return definition.handler(input);
  };
  return { requests, evidence, runtime, invoke };
}

test("Papercut tools retain canonical evidence, filtering, pagination, and all capture links", async () => {
  const { invoke, evidence, requests, runtime } = fixture();
  assert.deepEqual(await invoke("company_os_list_papercuts", {
    status: "open", category: "broken-tool", severity: "high", recurring: true, limit: 2, offset: 4,
  }), evidence);
  assert.equal(requests[0].url.pathname, `/api/company/companies/${company}/papercuts`);
  assert.equal(requests[0].url.searchParams.get("offset"), "4");
  assert.equal(requests[0].url.searchParams.get("category"), "broken-tool");
  assert.equal(requests[0].url.searchParams.get("recurring"), "true");
  assert.deepEqual(await invoke("company_os_list_papercut_occurrences", { papercut_id: papercut, limit: 2, offset: 2 }), evidence);
  assert.equal(requests[1].url.pathname, `/api/company/companies/${company}/papercuts/${papercut}/occurrences`);
  assert.equal(requests[1].url.searchParams.get("offset"), "2");
  const capture = { summary: "Tool timed out", context: "Retry worked", category: "flaky-command", severity: "high",
    run_id: run, task_id: task, step_index: 3, step_external_id: "step-a", tool_call_id: "call-a", tool_name: "shell" };
  assert.deepEqual(await invoke("company_os_papercut", { ...capture, confirm: true }), evidence);
  assert.equal(requests[2].method, "POST");
  assert.deepEqual(requests[2].body, capture);
  await invoke("company_os_resolve_papercut", { papercut_id: papercut, note: "Verified retry fix", confirm: true });
  assert.equal(requests[3].url.pathname, `/api/company/companies/${company}/papercuts/${papercut}/resolve`);
  assert.deepEqual(requests[3].body, { note: "Verified retry fix" });
  await invoke("company_os_promote_papercut", { papercut_id: papercut, title: "Fix timeout", specification: "Retry safely",
    owner_persona: "engineer", priority: 80, confirm: true });
  assert.equal(requests[4].url.pathname, `/api/company/companies/${company}/papercuts/${papercut}/promote-task`);
  assert.deepEqual(requests[4].body, { title: "Fix timeout", specification: "Retry safely", owner_persona: "engineer", priority: 80 });
  for (const request of requests) assert.equal(request.headers.get("x-hsm-principal-token"), "test-principal");
  assert.equal(runtime.toolDefinitions.get("company_os_list_papercuts")?.authority, "read_only");
  assert.equal(runtime.toolDefinitions.get("company_os_papercut")?.authority, "governed");
});

test("Papercut mutations respect strict and bound approvals, and every operation rejects another tenant", async () => {
  const inputs = [
    ["company_os_list_papercuts", {}],
    ["company_os_list_papercut_occurrences", { papercut_id: papercut }],
    ["company_os_papercut", { summary: "Failure" }],
    ["company_os_resolve_papercut", { papercut_id: papercut }],
    ["company_os_promote_papercut", { papercut_id: papercut }],
  ] as const;
  for (const mode of ["strict", "bound"] as const) {
    const { invoke, requests } = fixture(mode);
    // Without confirm both modes refuse locally. In bound mode confirm=true
    // only asks a person to admit the exact request on the host
    // (remote-bound-approvals.test.ts), so it is never authority by itself.
    for (const [name, input] of inputs.slice(2)) {
      await assert.rejects(async () => invoke(name, input), /Approval confirmation required/);
    }
    for (const [name, input] of inputs) {
      await assert.rejects(async () => invoke(name, { ...input, company_id: task, confirm: true, approval_id: "approval-a" }), /bound to/);
    }
    assert.equal(requests.length, 0, "refused operations must never reach the API");
  }
});

test("Papercut capture rejects empty evidence, unsupported categories, oversized context, and unbound step links", async () => {
  const { invoke, requests, runtime } = fixture();
  assert.ok(runtime.toolDefinitions.has("company_os_papercut"));
  for (const input of [
    { summary: "   " }, { summary: "Failure", category: "unknown" },
    { summary: "Failure", context: "x".repeat(2001) }, { summary: "Failure", step_index: 1 },
    { summary: "Failure", step_external_id: "step-a" },
  ]) await assert.rejects(async () => invoke("company_os_papercut", { ...input, confirm: true }));
  assert.equal(requests.length, 0);
});
