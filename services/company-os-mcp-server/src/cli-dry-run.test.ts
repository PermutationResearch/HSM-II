import assert from "node:assert/strict";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { executeCli, parseCliArgs } from "./cli.js";

function capturingFetch(routes: Record<string, unknown>) {
  const requests: Array<{ method: string; pathname: string; idempotencyKey: string | null; body?: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const pathname = new URL(input.toString()).pathname;
    requests.push({
      method: init?.method ?? "GET",
      pathname,
      idempotencyKey: new Headers(init?.headers).get("idempotency-key"),
      body: init?.body ? JSON.parse(String(init.body)) : undefined,
    });
    return new Response(JSON.stringify(routes[pathname] ?? {}), {
      headers: { "Content-Type": "application/json" },
    });
  };
  return { fetchImpl, requests };
}

test("parser accepts --dry-run and --idempotency-key without changing existing command shapes", () => {
  const planned = parseCliArgs([
    "task", "create", "--title", "Ship receipts", "--idempotency-key", "op-2026-08-27-a", "--dry-run",
  ]);
  assert.equal(planned.kind, "task_create");
  assert.equal((planned as { dryRun?: true }).dryRun, true);
  assert.equal((planned as { idempotencyKey?: string }).idempotencyKey, "op-2026-08-27-a");

  const plain = parseCliArgs(["task", "create", "--title", "Ship receipts"]);
  assert.ok(!("dryRun" in plain), "dryRun must be absent when --dry-run is not passed");
  assert.ok(!("idempotencyKey" in plain), "idempotencyKey must be absent when the flag is not passed");
});

test("task create --dry-run plans the canonical request without sending or requiring --confirm", async () => {
  const { fetchImpl, requests } = capturingFetch({});
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const result = await executeCli(
    parseCliArgs(["task", "create", "--title", "Ship receipts", "--idempotency-key", "op-key-1", "--dry-run"]),
    client,
  ) as { dry_run?: boolean; planned_request?: { method: string; path: string; body?: Record<string, unknown>; headers?: Record<string, string> } };
  assert.equal(result.dry_run, true);
  assert.equal(result.planned_request?.method, "POST");
  assert.equal(result.planned_request?.path, "/api/company/companies/company-1/tasks");
  assert.equal(result.planned_request?.body?.title, "Ship receipts");
  assert.equal(result.planned_request?.headers?.["Idempotency-Key"], "op-key-1");
  assert.equal(requests.length, 0, "a dry run must not reach the server");

  await executeCli(
    parseCliArgs(["task", "create", "--title", "Ship receipts", "--idempotency-key", "op-key-1", "--confirm"]),
    client,
  );
  assert.equal(requests.length, 1, "the same client must still execute real mutations after a dry run");
  assert.equal(requests[0].method, "POST");
});

test("task create sends the Idempotency-Key header the server registers", async () => {
  const { fetchImpl, requests } = capturingFetch({});
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  await executeCli(
    parseCliArgs(["task", "create", "--title", "Ship receipts", "--idempotency-key", "op-key-2", "--confirm"]),
    client,
  );
  assert.equal(requests[0].idempotencyKey, "op-key-2");
  await executeCli(parseCliArgs(["task", "create", "--title", "Ship receipts", "--confirm"]), client);
  assert.equal(requests[1].idempotencyKey, null, "no header without the flag");
});

test("approval decide --dry-run still performs its authoritative reads but plans the decision", async () => {
  const { fetchImpl, requests } = capturingFetch({
    "/api/company/companies/company-1/workflow-approvals": {
      approvals: [{ id: "approval-1", status: "pending" }],
    },
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const result = await executeCli(
    parseCliArgs(["approval", "approve", "approval-1", "--reason", "looks right", "--dry-run"]),
    client,
  ) as { dry_run?: boolean; planned_request?: { method: string; path: string; body?: Record<string, unknown> } };
  assert.equal(result.dry_run, true);
  assert.equal(result.planned_request?.method, "POST");
  assert.equal(
    result.planned_request?.path,
    "/api/company/companies/company-1/workflow-approvals/approval-1/decision",
  );
  assert.equal(result.planned_request?.body?.decision, "approved");
  assert.deepEqual(requests.map((request) => request.method), ["GET"], "only the pre-read may reach the server");
});

test("steer --dry-run plans the governed mutation", async () => {
  const { fetchImpl, requests } = capturingFetch({});
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const result = await executeCli(
    parseCliArgs(["steer", "run-1", "--text", "focus on the failing check", "--dry-run"]),
    client,
  ) as { dry_run?: boolean; planned_request?: { method: string; path: string } };
  assert.equal(result.dry_run, true);
  assert.equal(result.planned_request?.method, "POST");
  assert.match(result.planned_request?.path ?? "", /run-1\/steer/);
  assert.equal(requests.length, 0);
});

test("run pause and resume are governed operator-hold verbs", async () => {
  const parsed = parseCliArgs(["run", "pause", "run-1", "--reason", "hold for review", "--for", "2h", "--idempotency-key", "hold-1"]);
  assert.equal(parsed.kind, "run_pause");
  assert.equal((parsed as { holdMs?: number }).holdMs, 2 * 60 * 60 * 1000);
  assert.throws(() => parseCliArgs(["run", "pause", "run-1", "--for", "8d"]), /at most 7d/);
  assert.throws(() => parseCliArgs(["run", "attach", "run-1"]), /run expects .*pause, resume/);

  const { fetchImpl, requests } = capturingFetch({});
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const before = Date.now();
  await executeCli(
    parseCliArgs(["run", "pause", "run-1", "--reason", "hold", "--for", "2h", "--idempotency-key", "hold-1", "--confirm"]),
    client,
  );
  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].pathname, "/api/company/companies/company-1/agent-runs/run-1/pause");
  assert.equal(requests[0].idempotencyKey, "hold-1");
  const body = requests[0].body as { reason?: string; deadline_ms?: number };
  assert.equal(body.reason, "hold");
  assert.ok(
    typeof body.deadline_ms === "number" &&
      body.deadline_ms >= before + 2 * 60 * 60 * 1000 &&
      body.deadline_ms <= Date.now() + 2 * 60 * 60 * 1000,
    "deadline must be now + the requested hold",
  );

  // The operator-hold release is `wait-resume` (wait_poller::post_resume_run,
  // body {reason}). `/resume` is the worker's claim-bound resume
  // (agent_runs::resume_agent_run) and refuses a body without claim_id.
  await executeCli(parseCliArgs(["run", "resume", "run-1", "--reason", "reviewed", "--confirm"]), client);
  assert.equal(requests[1].pathname, "/api/company/companies/company-1/agent-runs/run-1/wait-resume");
  assert.deepEqual(requests[1].body, { reason: "reviewed" });

  const plan = await executeCli(parseCliArgs(["run", "resume", "run-1", "--dry-run"]), client) as {
    dry_run?: boolean;
    planned_request?: { path: string };
  };
  assert.equal(plan.dry_run, true);
  assert.match(plan.planned_request?.path ?? "", /run-1\/wait-resume$/);
  assert.equal(requests.length, 2, "the dry run must not reach the server");
});
