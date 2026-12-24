import assert from "node:assert/strict";
import test from "node:test";

import {
  acquireSyncProcessLock,
  applyProjection,
  beadFacts,
  beadsEpochSourceRevision,
  canonicalGateSummary,
  canonicalBeadsGateRows,
  canonicalBeadsSnapshotDigest,
  createSyncClient,
  evidenceTasks,
  projectionCapabilityRefs,
  projectionSyncLockPath,
  readStableBeadsEpoch,
  requireLinkedBeads,
  requireProjectionInStep,
  runBoundedPeriodic,
  syncOnce,
  worldRepairReference,
} from "./sync-br-bv-company-os.mjs";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

test("only explicitly labelled Beads opt into unattended Company OS execution", () => {
  const ordinary = projectionCapabilityRefs({ id: "hsm-ordinary", labels: ["backend"] });
  const unattended = projectionCapabilityRefs({ id: "hsm-proof", labels: ["company-os-auto"] });
  assert.equal(
    ordinary.some((entry) => entry.kind === "mode" && entry.ref === "unattended"),
    false,
  );
  assert.equal(
    unattended.some((entry) => entry.kind === "mode" && entry.ref === "unattended"),
    true,
  );
  assert.equal(
    unattended.some((entry) => entry.kind === "ticket" && entry.ref === "hsm-proof"),
    true,
  );
});

test("projection evidence exposes the canonical claim-eligibility gate fields", () => {
  assert.deepEqual(canonicalGateSummary([]), {
    status: "not_recorded",
    all_required_passed: true,
    critical: 0,
    passed: 0,
    failed: 0,
    total: 0,
  });
  assert.deepEqual(canonicalGateSummary([{ passed: true }, { passed: false }]), {
    status: "failing",
    all_required_passed: false,
    critical: 1,
    passed: 1,
    failed: 1,
    total: 2,
  });
});

test("projection script anchors runtime paths to its repository, not the caller cwd", () => {
  const source = readFileSync(resolve(import.meta.dirname, "sync-br-bv-company-os.mjs"), "utf8");
  assert.match(source, /resolve\(dirname\(fileURLToPath\(import\.meta\.url\)\), "\.\."\)/);
  assert.doesNotMatch(source, /const root = process\.cwd\(\)/);
  assert.match(source, /process\.env\.HSM_BR_BV_BINDING_FILE/);
});

test("projection lock follows the selected binding without changing the canonical default", () => {
  const canonical = resolve("/repo", ".env.br-bv.local");
  const isolated = resolve("/private/tmp", "five-loop-binding.env");
  assert.equal(projectionSyncLockPath(canonical), `${canonical}.sync.lock`);
  assert.equal(projectionSyncLockPath(isolated), `${isolated}.sync.lock`);
  assert.notEqual(projectionSyncLockPath(canonical), projectionSyncLockPath(isolated));
});

const companyId = "11111111-1111-4111-8111-111111111111";
const digest = (letter) => letter.repeat(64);
const bead = (id, status = "open", extra = {}) => ({
  id,
  status,
  title: `Title ${id}`,
  updated_at: "2026-07-30T12:00:00Z",
  priority: 1,
  labels: [],
  ...extra,
});

// A Company OS that records every call and answers the projection route from `outcomes`.
function fakeCompany({
  issues,
  ready = [],
  outcomes,
  links = [],
  enrolled = true,
  workspace = "/ws",
}) {
  const calls = [];
  const client = {
    async requireEnrolled() {
      if (!enrolled)
        throw Object.assign(new Error("approve code ABCD-EFGH"), { name: "EnrollmentRequired" });
    },
    async request(path, { method = "GET", body } = {}) {
      calls.push({ method, path, body });
      if (path === "") return { company: { id: companyId, hsmii_home: workspace } };
      if (path.startsWith("/beads/correlations")) return { correlations: links };
      if (path === "/beads/projection/apply")
        return { outcomes: body.beads.flatMap((entry) => outcomes[entry.bead_id]) };
      return {};
    },
  };
  const readEpoch = async () => ({
    snapshot: { scope: "all", complete: true, issues },
    readyIssues: issues.filter((issue) => ready.includes(issue.id)),
    priorities: [],
    gatesByIssue: {},
    snapshotDigest: digest("a"),
    epochDigest: digest("b"),
    attempts: 1,
  });
  const run = () =>
    syncOnce({ config: { companyId }, client, readEpoch, expectedWorkspace: "/ws" });
  const events = () =>
    calls.filter(({ path }) => path.endsWith("reconciliation-events")).map(({ body }) => body);
  const evidence = () =>
    calls.filter(({ path }) => path.endsWith("bead-evidence")).map(({ body }) => body);
  return { calls, run, events, evidence };
}
const outcome = (id, kind, task, state, reason) => ({
  bead_id: id,
  outcome: kind,
  task_id: task,
  state,
  reason,
});

test("the sync reports facts about a Bead and never a task state or an owner", () => {
  const facts = beadFacts(
    bead("hsm-a", "open", { description: "Do it", acceptance_criteria: "Done" }),
    new Set(["hsm-a"]),
  );
  assert.deepEqual(Object.keys(facts).sort(), [
    "bead_id",
    "capability_refs",
    "priority",
    "ready",
    "specification",
    "status",
    "title",
    "updated_at",
  ]);
  assert.equal(facts.ready, true);
  assert.equal(facts.priority, 90);
  assert.match(facts.specification, /^Canonical Bead: hsm-a\n\nDo it\n\nAcceptance: Done\n\n/);
});

test("a sync writes only through the projection, evidence and health routes", async () => {
  const company = fakeCompany({
    issues: [
      bead("hsm-a"),
      bead("hsm-b", "closed"),
      bead("repair-1", "open", {
        external_ref: `companyos-world-repair:${companyId}:22222222-2222-4222-8222-222222222222`,
      }),
    ],
    ready: ["hsm-a"],
    links: [
      { bead_id: "repair-1", task_id: "task-r", phase: "linked", provenance: "world_repair" },
    ],
    outcomes: {
      "hsm-a": [outcome("hsm-a", "created", "task-a", "open")],
      "hsm-b": [outcome("hsm-b", "unchanged", undefined, undefined, "bead_is_over")],
    },
  });
  const summary = await company.run();

  assert.equal(summary.createdTasks, 1);
  assert.deepEqual(
    [
      ...new Set(company.calls.filter(({ method }) => method === "POST").map(({ path }) => path)),
    ].sort(),
    [
      "/beads/projection/apply",
      "/flywheel/bead-evidence",
      "/flywheel/projection-reconciliation-events",
    ],
  );
  const applied = company.calls.find(({ path }) => path === "/beads/projection/apply").body.beads;
  assert.deepEqual(
    applied.map((entry) => entry.bead_id),
    ["hsm-a", "hsm-b"],
    "repair Beads have their own route",
  );
  assert.deepEqual(
    company
      .evidence()
      .map((entry) => entry.task_id)
      .sort(),
    ["task-a", "task-r"],
  );
  const revision = beadsEpochSourceRevision(digest("a"), digest("b"));
  assert.ok(company.evidence().every((entry) => entry.source_revision === revision));
  assert.deepEqual(
    company.events().map((entry) => entry.event_type),
    ["started", "succeeded"],
  );
  assert.equal(company.events()[1].source_revision, revision);
});

test("one Bead out of step fails the run after the others are recorded", async () => {
  const company = fakeCompany({
    issues: [bead("hsm-a"), bead("hsm-b", "closed"), bead("hsm-c", "closed")],
    ready: ["hsm-a"],
    outcomes: {
      "hsm-a": [outcome("hsm-a", "unchanged", "task-a", "open")],
      "hsm-b": [outcome("hsm-b", "deferred", "task-b", "in_progress", "active_run")],
      "hsm-c": [outcome("hsm-c", "held", "task-c", "waiting_admin", "waiting_for_person")],
    },
  });
  await assert.rejects(company.run(), { name: "ProjectionDriftError" });
  assert.deepEqual(
    company.evidence().map((entry) => entry.task_id),
    ["task-a"],
  );
  const [, failed] = company.events();
  assert.equal(failed.event_type, "failed");
  assert.equal(failed.error_class, "ProjectionDriftError");
  assert.deepEqual(failed.summary, {
    unresolvedProjectionDrift: 2,
    reasons: { "deferred:active_run": 1, "held:waiting_for_person": 1 },
    retryable: true,
  });
  assert.doesNotThrow(() => requireProjectionInStep([outcome("hsm-a", "moved", "task-a", "open")]));
});

test("an unapproved worker stops the sync before it reads or writes anything", async () => {
  const company = fakeCompany({ issues: [bead("hsm-a")], outcomes: {}, enrolled: false });
  await assert.rejects(company.run(), { name: "EnrollmentRequired", message: /ABCD-EFGH/ });
  assert.deepEqual(company.calls, []);

  const config = { companyId, consoleUrl: "http://console.test" };
  const identity = {
    ensure: async () => ({ state: "enrollment_pending", user_code: "ABCD-EFGH" }),
  };
  await assert.rejects(createSyncClient(config, { identity }).requireEnrolled(), {
    name: "EnrollmentRequired",
    message: /approve code ABCD-EFGH in http:\/\/console\.test\/workspace\/governance/,
  });
});

test("every request carries the worker token, the host credential and the company binding", async () => {
  const seen = [];
  const client = createSyncClient(
    {
      companyId,
      apiBase: "http://company.test",
      executorToken: "executor",
      bearerToken: "transport",
    },
    {
      identity: { withAccess: (send) => send("hsmp_access") },
      fetchImpl: async (url, init) => {
        seen.push({ url, init });
        return Response.json({});
      },
    },
  );
  await client.request("");
  await client.request("/beads/projection/apply", { method: "POST", body: {} });
  assert.deepEqual(
    seen.map(({ url }) => url),
    [
      `http://company.test/api/company/companies/${companyId}`,
      `http://company.test/api/company/companies/${companyId}/beads/projection/apply`,
    ],
  );
  for (const { init } of seen) {
    assert.equal(init.redirect, "error");
    assert.equal(init.headers.authorization, "Bearer transport");
    assert.equal(init.headers["x-hsm-principal-token"], "hsmp_access");
    assert.equal(init.headers["x-hsm-beads-outbox-executor"], "executor");
    assert.equal(init.headers["x-hsm-principal-company-id"], companyId);
  }
});

test("an incomplete ledger read or a silent server fails instead of ending work", async () => {
  const link = {
    bead_id: "hsm-gone",
    task_id: "task-1",
    phase: "linked",
    provenance: "canonical_br_bv_opener",
  };
  assert.throws(() => requireLinkedBeads([bead("hsm-a")], [link]), /missing linked issue hsm-gone/);
  assert.doesNotThrow(() => requireLinkedBeads([bead("hsm-gone")], [link]));
  await assert.rejects(
    applyProjection({
      request: async () => ({ outcomes: [] }),
      issues: [bead("hsm-a")],
      readyIds: new Set(),
    }),
    /no projection outcome for hsm-a/,
  );
});

test("Beads are applied at most fifty at a time", async () => {
  const sizes = [];
  const issues = Array.from({ length: 120 }, (_, n) => bead(`hsm-${n}`));
  const outcomes = await applyProjection({
    issues,
    readyIds: new Set(),
    request: async (_path, { body }) => {
      sizes.push(body.beads.length);
      return { outcomes: body.beads.map((entry) => outcome(entry.bead_id, "unchanged")) };
    },
  });
  assert.deepEqual(sizes, [50, 50, 20]);
  assert.equal(outcomes.length, 120);
});

test("evidence follows the live task of a reopened Bead, and an ended task only when there is no live one", () => {
  const tasks = evidenceTasks(
    [
      outcome("hsm-a", "unchanged", "old", "cancelled"),
      outcome("hsm-a", "moved", "new", "open"),
      outcome("hsm-b", "unchanged", "ended", "done"),
    ],
    [],
  );
  assert.deepEqual(tasks, [
    { beadId: "hsm-a", taskId: "new" },
    { beadId: "hsm-b", taskId: "ended" },
  ]);
});

test("canonical snapshot digest is order and object-key stable but content-sensitive", () => {
  const left = [
    { id: "bead-2", status: "open", nested: { z: 2, a: 1 } },
    { id: "bead-1", status: "closed" },
  ];
  const reordered = [
    { status: "closed", id: "bead-1" },
    { nested: { a: 1, z: 2 }, status: "open", id: "bead-2" },
  ];
  assert.equal(canonicalBeadsSnapshotDigest(left), canonicalBeadsSnapshotDigest(reordered));
  assert.notEqual(
    canonicalBeadsSnapshotDigest(left),
    canonicalBeadsSnapshotDigest([{ ...left[0], status: "closed" }, left[1]]),
  );
});

test("stable Beads epoch retries mixed readiness and gates then returns one persisted epoch digest", async () => {
  let observation = 0;
  const versions = ["v1", "v2", "v2", "v2"];
  const epoch = await readStableBeadsEpoch({
    maxAttempts: 2,
    readFullSnapshot: () => {
      const version = versions[observation];
      observation += 1;
      return [{ id: "bead-1", status: version === "v1" ? "open" : "closed", updated_at: version }];
    },
    readReadyIssues: () => {
      const version = versions[Math.max(0, observation - 1)];
      return version === "v1" ? [{ id: "bead-1" }] : [];
    },
    readPriorities: () => [{ issue_id: "bead-1", score: 1 }],
    readGates: (issue) => [{ passed: issue.status === "closed", status: issue.status }],
  });

  assert.equal(observation, 4);
  assert.equal(epoch.attempts, 2);
  assert.equal(epoch.snapshot.issues[0].status, "closed");
  assert.deepEqual(epoch.readyIssues, []);
  assert.deepEqual(epoch.gatesByIssue["bead-1"], [{ passed: true, status: "closed" }]);
  assert.match(epoch.snapshotDigest, /^[0-9a-f]{64}$/);
  assert.match(epoch.epochDigest, /^[0-9a-f]{64}$/);
  assert.equal(
    beadsEpochSourceRevision(epoch.snapshotDigest, epoch.epochDigest),
    `beads-snapshot-sha256:${epoch.snapshotDigest};epoch-sha256:${epoch.epochDigest}`,
  );
});

test("proof-scoped epoch excludes every issue, readiness row, priority, and gate outside its unique label", async () => {
  const gateReads = [];
  const scoped = await readStableBeadsEpoch({
    projectionScopeLabel: "mcp-five-loop-proof-scope-abc123",
    readFullSnapshot: async () => ({
      issues: [
        { id: "proof-bead", labels: ["company-os-auto", "mcp-five-loop-proof-scope-abc123"] },
        { id: "unrelated-bead", labels: ["company-os-auto"] },
      ],
    }),
    readReadyIssues: async () => ({ issues: [{ id: "proof-bead" }, { id: "unrelated-bead" }] }),
    readPriorities: async () => ({
      items: [
        { issue_id: "proof-bead", score: 10 },
        { issue_id: "unrelated-bead", score: 99 },
      ],
    }),
    readGates: async (issue) => {
      gateReads.push(issue.id);
      return { results: [{ passed: issue.id === "proof-bead" }] };
    },
  });

  assert.deepEqual(
    scoped.snapshot.issues.map((issue) => issue.id),
    ["proof-bead"],
  );
  assert.deepEqual(
    scoped.readyIssues.map((issue) => issue.id),
    ["proof-bead"],
  );
  assert.deepEqual(
    scoped.priorities.map((entry) => entry.issue_id),
    ["proof-bead"],
  );
  assert.deepEqual(Object.keys(scoped.gatesByIssue), ["proof-bead"]);
  assert.deepEqual([...new Set(gateReads)], ["proof-bead"]);
});

test("stable Beads epoch fails closed when every observation changes", async () => {
  let revision = 0;
  await assert.rejects(
    readStableBeadsEpoch({
      maxAttempts: 2,
      readFullSnapshot: () => [{ id: "bead-1", updated_at: String((revision += 1)) }],
      readReadyIssues: () => [],
      readPriorities: () => [],
      readGates: () => [],
    }),
    /changed during 2 observation attempts/,
  );
});

test("stable Beads epoch removes non-semantic bv float jitter but preserves material priority changes", async () => {
  let jitterRead = 0;
  const stable = await readStableBeadsEpoch({
    maxAttempts: 1,
    readFullSnapshot: () => [{ id: "bead-1", status: "open" }],
    readReadyIssues: () => [{ id: "bead-1" }],
    readPriorities: () => [
      {
        issue_id: "bead-1",
        impact_score: jitterRead++ % 2 === 0 ? 0.3405139897186444 : 0.3405139938280415,
        explanation: {
          status: {
            computed_at: jitterRead % 2 === 0 ? "2026-07-30T21:18:28Z" : "2026-07-30T21:18:29Z",
          },
          top_reasons: [{ weight: jitterRead % 2 === 0 ? 0.0422783831 : 0.0422783877 }],
        },
      },
    ],
    readGates: () => [],
  });
  assert.equal(stable.attempts, 1);
  assert.equal(stable.priorities[0].impact_score, 0.34051);
  assert.equal(stable.priorities[0].explanation.top_reasons[0].weight, 0.04228);
  assert.deepEqual(stable.priorities[0].explanation.status, {});

  let materialRead = 0;
  await assert.rejects(
    readStableBeadsEpoch({
      maxAttempts: 2,
      readFullSnapshot: () => [{ id: "bead-1", status: "open" }],
      readReadyIssues: () => [{ id: "bead-1" }],
      readPriorities: () => [
        {
          issue_id: "bead-1",
          impact_score: materialRead++ % 2 === 0 ? 0.340514 : 0.350514,
        },
      ],
      readGates: () => [],
    }),
    /changed during 2 observation attempts/,
  );
});

test("bounded periodic execution never overlaps ticks in one process", async () => {
  let active = 0;
  let peak = 0;
  let calls = 0;
  const sleeps = [];

  const results = await runBoundedPeriodic({
    iterations: 3,
    intervalMs: 5,
    sleep: async (milliseconds) => {
      sleeps.push(milliseconds);
    },
    runOnce: async () => {
      calls += 1;
      active += 1;
      peak = Math.max(peak, active);
      await Promise.resolve();
      active -= 1;
      return calls;
    },
  });

  assert.deepEqual(results, [1, 2, 3]);
  assert.equal(peak, 1);
  assert.deepEqual(sleeps, [5, 5]);
});

test("bounded periodic execution rejects unbounded or invalid configuration", async () => {
  await assert.rejects(
    runBoundedPeriodic({ iterations: Infinity, intervalMs: 1, runOnce: async () => {} }),
    /finite positive integer/,
  );
  await assert.rejects(
    runBoundedPeriodic({ iterations: 1, intervalMs: 0, runOnce: async () => {} }),
    /positive integer/,
  );
});

test("bounded periodic execution fails closed and stops after a failed tick", async () => {
  let calls = 0;
  await assert.rejects(
    runBoundedPeriodic({
      iterations: 3,
      intervalMs: 1,
      sleep: async () => {},
      runOnce: async () => {
        calls += 1;
        throw new Error("snapshot unavailable");
      },
    }),
    /snapshot unavailable/,
  );
  assert.equal(calls, 1);
});

test("supervised periodic execution retries failed-closed ticks without overlap", async () => {
  let calls = 0;
  const errors = [];
  const results = await runBoundedPeriodic({
    iterations: 2,
    intervalMs: 1,
    sleep: async () => {},
    continueOnError: true,
    onError: (error) => errors.push(error.message),
    runOnce: async () => {
      calls += 1;
      if (calls === 1) throw new Error("Beads unavailable");
      return "recovered";
    },
  });
  assert.deepEqual(results, [null, "recovered"]);
  assert.deepEqual(errors, ["Beads unavailable"]);
});

test("cross-process lock refuses live owners and recovers stale owners", () => {
  const fixture = mkdtempSync(resolve(tmpdir(), "hsm-beads-sync-lock-"));
  const lockPath = resolve(fixture, "sync.lock");
  const release = acquireSyncProcessLock(lockPath, { pid: 41, isProcessAlive: () => true });
  assert.throws(
    () => acquireSyncProcessLock(lockPath, { pid: 42, isProcessAlive: () => true }),
    /another Beads projection sync owns/,
  );
  release();
  assert.equal(existsSync(lockPath), false);

  writeFileSync(lockPath, "99\n", { mode: 0o600 });
  const releaseRecovered = acquireSyncProcessLock(lockPath, {
    pid: 43,
    isProcessAlive: () => false,
  });
  releaseRecovered();
  assert.equal(existsSync(lockPath), false);
});

test("world repair references stay tenant-bound", () => {
  const company = "11111111-1111-4111-8111-111111111111";
  const episode = "22222222-2222-4222-8222-222222222222";
  const issue = {
    id: "repair-1",
    external_ref: `companyos-world-repair:${company}:${episode}`,
    labels: ["world-repair"],
  };
  assert.deepEqual(worldRepairReference(issue, company), {
    companyId: company,
    episodeId: episode,
  });
  assert.throws(() => worldRepairReference(issue, episode), /cross-company/);
});

test("current br closure requirements remain visible without blocking repair claim", () => {
  const rows = canonicalBeadsGateRows({
    current_status: "open",
    history: [],
    legacy_results: [],
    gated_transitions: [
      {
        from: "open",
        to: "closed",
        gates: [{ gate: "world_regression_verified", satisfied: false }],
      },
      { from: "open", to: "in_progress", gates: [{ gate: "claim_ready", satisfied: true }] },
    ],
  });
  const summary = canonicalGateSummary(rows);
  assert.equal(summary.all_required_passed, true);
  assert.equal(summary.closure.all_required_passed, false);
  assert.equal(
    canonicalGateSummary(
      canonicalBeadsGateRows({
        current_status: "open",
        history: [],
        legacy_results: [],
        gated_transitions: [
          { from: "open", to: "in_progress", gates: [{ gate: "claim_ready", satisfied: false }] },
        ],
      }),
    ).all_required_passed,
    false,
  );
});
