import assert from "node:assert/strict";
import test from "node:test";

import { apiRequest, drainOnce } from "./company-os-beads-outbox-worker.mjs";

const companyId = "11111111-1111-4111-8111-111111111111";

function config() {
  return {
    repoRoot: process.cwd(),
    apiBase: "http://company.test",
    companyId,
    principalToken: "company-principal",
    executorToken: "executor-secret",
    bearerToken: "transport-secret",
    actor: "beads-daemon",
    version: "test-v1",
    instanceId: "worker-instance-test",
    intervalMs: 250,
    limit: 25,
    reconcileGraceMs: 10_000,
  };
}

function operation(overrides = {}) {
  return {
    id: "22222222-2222-4222-8222-222222222222",
    company_id: companyId,
    bead_id: "hsm-proof",
    operation: "claim",
    request_hash: "a".repeat(64),
    ...overrides,
  };
}

function requestHarness(byStatus) {
  const calls = [];
  const request = async (_config, path, options = {}) => {
    calls.push({ path, options });
    if (path.endsWith("/heartbeat")) return { accepted: true };
    const query = new URL(`http://local${path}`).searchParams;
    if (path.includes("/beads/outbox?")) return { operations: byStatus[query.get("status")] ?? [] };
    if (/\/beads\/outbox\/[0-9a-f-]+$/.test(path)) {
      return { attempts: [{ started_at: new Date(Date.now() - 60_000).toISOString() }] };
    }
    if (path.endsWith("/begin")) return { created: true, operation_status: "executing" };
    if (path.endsWith("/observe") || path.endsWith("/reconcile")) return { recorded: true };
    throw new Error(`unexpected request ${path}`);
  };
  return { calls, request };
}

test("prepared claim begins once, executes governed mutation, and settles only after stable readback", async () => {
  const prepared = operation();
  const { calls, request } = requestHarness({ prepared: [prepared] });
  const commands = [];
  const command = (_config, args) => {
    commands.push(args);
    if (args[0] === "show") return { status: 0, stdout: JSON.stringify([{ id: prepared.bead_id, status: "in_progress" }]), stderr: "", error: null };
    return { status: 0, stdout: JSON.stringify({ id: prepared.bead_id, status: "in_progress" }), stderr: "", error: null };
  };

  const result = await drainOnce(config(), { request, command });

  assert.deepEqual(result, [{ operation_id: prepared.id, outcome: "applied" }]);
  assert.equal(commands.filter((args) => args[0] === "update").length, 1);
  assert.equal(commands.filter((args) => args[0] === "show").length, 2);
  const begin = calls.find((call) => call.path.endsWith("/begin"));
  assert.equal(begin.options.body.executor_identity, undefined);
  const observed = calls.find((call) => call.path.endsWith("/observe"));
  assert.equal(observed.options.body.classification, "applied");
  assert.equal(observed.options.body.external_status, "in_progress");
});

test("crash-recovered executing operation is read back and never re-executed", async () => {
  const executing = operation();
  const { calls, request } = requestHarness({ executing: [executing] });
  const commands = [];
  const command = (_config, args) => {
    commands.push(args);
    return { status: 0, stdout: JSON.stringify([{ id: executing.bead_id, status: "in_progress" }]), stderr: "", error: null };
  };

  const result = await drainOnce(config(), { request, command });

  assert.deepEqual(result, [{ operation_id: executing.id, outcome: "applied_from_readback" }]);
  assert.equal(commands.every((args) => args[0] === "show"), true);
  assert.equal(commands.length, 2);
  const observed = calls.find((call) => call.path.endsWith("/observe"));
  assert.equal(observed.options.body.classification, "lost_success");
});

test("crash-recovered executing operation with unchanged state becomes reconciliation-required", async () => {
  const executing = operation();
  const { calls, request } = requestHarness({ executing: [executing] });
  const commands = [];
  const command = (_config, args) => {
    commands.push(args);
    return { status: 0, stdout: JSON.stringify([{ id: executing.bead_id, status: "open" }]), stderr: "", error: null };
  };

  const result = await drainOnce(config(), { request, command });

  assert.deepEqual(result, [{ operation_id: executing.id, outcome: "reconciliation_required" }]);
  assert.equal(commands.every((args) => args[0] === "show"), true);
  assert.equal(calls.find((call) => call.path.endsWith("/observe")).options.body.classification, "ambiguous");
  assert.equal(calls.some((call) => call.path.endsWith("/reconcile")), false);
});

test("reconciliation-required close uses definitive canonical readback", async () => {
  const pending = operation({ operation: "close" });
  const { calls, request } = requestHarness({ reconciliation_required: [pending] });
  const command = () => ({ status: 0, stdout: JSON.stringify([{ id: pending.bead_id, status: "closed" }]), stderr: "", error: null });

  const result = await drainOnce(config(), { request, command });

  assert.deepEqual(result, [{ operation_id: pending.id, outcome: "applied_from_readback" }]);
  const reconciled = calls.find((call) => call.path.endsWith("/reconcile"));
  assert.equal(reconciled.options.body.classification, "lost_success");
  assert.equal(reconciled.options.body.external_status, "closed");
});

test("API client binds both credentials to its configured company and refuses cross-company paths", async () => {
  const requests = [];
  const fetchImpl = async (url, init) => {
    requests.push({ url, init });
    return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
  };
  const cfg = config();
  await apiRequest(cfg, `/api/company/companies/${companyId}/beads/outbox?status=prepared`, { fetchImpl });
  const headers = new Headers(requests[0].init.headers);
  assert.equal(headers.get("x-hsm-principal-token"), "company-principal");
  assert.equal(headers.get("x-hsm-beads-outbox-executor"), "executor-secret");
  assert.equal(headers.get("authorization"), "Bearer transport-secret");
  assert.equal(requests[0].init.redirect, "error");

  await assert.rejects(
    apiRequest(cfg, "/api/company/companies/99999999-9999-4999-8999-999999999999/beads/outbox", { fetchImpl }),
    /cross-company/,
  );
  assert.equal(requests.length, 1);
});
