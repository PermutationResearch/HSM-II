import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import test from "node:test";

import { apiRequest, drainOnce } from "./company-os-beads-outbox-worker.mjs";
import { issueFromShow, revisionFingerprint } from "./lib/bead-fingerprint.mjs";

const WRAPPER = resolve(import.meta.dirname, "br-governed.mjs");
const REAL_BR = execFileSync("command", ["-v", "br"], { encoding: "utf8", shell: true }).trim();

// A real temporary ledger driven through the real governed wrapper; only the
// Company OS HTTP API is faked. `beforeMutation` runs just before the worker's
// claim/close reaches the wrapper, to stage a concurrent writer.
function governedLedger({ beforeMutation } = {}) {
  const cwd = mkdtempSync(resolve(tmpdir(), "outbox-worker-ledger-"));
  const raw = (args) => {
    const result = spawnSync(REAL_BR, args, { cwd, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr || result.stdout);
    return result.stdout.trim();
  };
  raw(["init", "--prefix", "proof"]);
  const commands = [];
  const command = (_config, args) => {
    commands.push(args);
    if (["update", "close"].includes(args[0])) beforeMutation?.(raw);
    const result = spawnSync(process.execPath, [WRAPPER, ...args], {
      cwd,
      encoding: "utf8",
      env: { ...process.env, HSM_REAL_BR: REAL_BR },
    });
    return { status: result.status, stdout: result.stdout || "", stderr: result.stderr || "", error: null };
  };
  const show = (id) => issueFromShow(JSON.parse(raw(["show", id, "--json"])));
  return { cwd, raw, command, commands, show, cleanup: () => rmSync(cwd, { recursive: true, force: true }) };
}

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

test("prepared claim begins once, executes a revision-guarded mutation, and settles on the exact predicted revision", async () => {
  const ledger = governedLedger();
  try {
    const beadId = ledger.raw(["create", "claim me", "--silent"]);
    const before = revisionFingerprint(ledger.show(beadId));
    const prepared = operation({ bead_id: beadId });
    const { calls, request } = requestHarness({ prepared: [prepared] });

    const [result] = await drainOnce(config(), { request, command: ledger.command });

    assert.equal(result.outcome, "applied");
    assert.equal(result.revisions.expected_before, before);
    assert.equal(result.revisions.observed, result.revisions.expected_after);
    const updates = ledger.commands.filter((args) => args[0] === "update");
    assert.equal(updates.length, 1);
    assert.deepEqual(updates[0].slice(-2), ["--if-revision", before]);
    assert.equal(ledger.show(beadId).assignee, "beads-daemon");
    const begin = calls.find((call) => call.path.endsWith("/begin"));
    assert.equal(begin.options.body.executor_identity, undefined);
    const observed = calls.find((call) => call.path.endsWith("/observe"));
    assert.equal(observed.options.body.classification, "applied");
    assert.equal(observed.options.body.external_status, "in_progress");
  } finally {
    ledger.cleanup();
  }
});

test("an edit landing between the worker's read and its claim is refused as stale_claim", async () => {
  const ledger = governedLedger({
    beforeMutation: (raw) => raw(["comments", "add", ledger.beadId, "someone else got here first"]),
  });
  try {
    ledger.beadId = ledger.raw(["create", "contested", "--silent"]);
    const prepared = operation({ bead_id: ledger.beadId });
    const { calls, request } = requestHarness({ prepared: [prepared] });

    const [result] = await drainOnce(config(), { request, command: ledger.command });

    assert.equal(result.outcome, "revision_conflict");
    const observed = calls.find((call) => call.path.endsWith("/observe"));
    assert.equal(observed.options.body.classification, "stale_claim");
    assert.equal(observed.options.body.external_status, "open");
    const after = ledger.show(ledger.beadId);
    assert.equal(after.status, "open", "the stale claim must not land");
    assert.equal(after.assignee, undefined);
  } finally {
    ledger.cleanup();
  }
});

test("guarded close predicts br's close fields exactly", async () => {
  const ledger = governedLedger();
  try {
    const beadId = ledger.raw(["create", "finish me", "--silent"]);
    ledger.raw(["update", beadId, "--claim", "--actor", "beads-daemon"]);
    const prepared = operation({ bead_id: beadId, operation: "close" });
    const { calls, request } = requestHarness({ prepared: [prepared] });

    const [result] = await drainOnce(config(), { request, command: ledger.command });

    assert.equal(result.outcome, "applied");
    assert.equal(result.revisions.observed, result.revisions.expected_after);
    assert.equal(ledger.show(beadId).close_reason, `Company OS terminal settlement ${prepared.id}`);
    assert.equal(calls.find((call) => call.path.endsWith("/observe")).options.body.external_status, "closed");
  } finally {
    ledger.cleanup();
  }
});

test("a Bead br reports missing is refused without a mutation; an unreadable one stays prepared", async () => {
  const ledger = governedLedger();
  try {
    const missing = operation({ bead_id: "proof-gone" });
    const harness = requestHarness({ prepared: [missing] });

    const [result] = await drainOnce(config(), { request: harness.request, command: ledger.command });

    assert.equal(result.outcome, "refused_missing");
    assert.equal(harness.calls.find((call) => call.path.endsWith("/observe")).options.body.external_status, "missing");
    assert.equal(ledger.commands.some((args) => args[0] === "update"), false);

    const broken = requestHarness({ prepared: [operation()] });
    const unreadable = () => ({ status: 1, stdout: "", stderr: "database is locked", error: null });
    const [skipped] = await drainOnce(config(), { request: broken.request, command: unreadable });
    assert.equal(skipped.outcome, "before_read_unavailable");
    assert.equal(broken.calls.some((call) => call.path.endsWith("/begin")), false);
  } finally {
    ledger.cleanup();
  }
});

test("crash-recovered executing operation is read back and never re-executed", async () => {
  const executing = operation();
  const { calls, request } = requestHarness({ executing: [executing] });
  const commands = [];
  const command = (_config, args) => {
    commands.push(args);
    return { status: 0, stdout: JSON.stringify([{ id: executing.bead_id, status: "in_progress", assignee: config().actor }]), stderr: "", error: null };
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
