import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

import {
  REQUIRED_INVARIANTS,
  evaluateQualification,
  persistQualificationArtifact,
  validateQualificationEvidence,
} from "./company-os-governed-action-qualification.mjs";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const DIGEST = `sha256:${"a".repeat(64)}`;

function passingEvidence() {
  const revisionId = "revision-r";
  return {
    schema: "hsm.company_os.governed_action_qualification.v1",
    run_id: "qualification-fixture",
    status: "passed",
    source: {
      commit: "0123456789abcdef0123456789abcdef01234567",
      coherent: true,
      artifacts: [
        { kind: "executable", path: "bin/hsm-console", sha256: DIGEST },
        { kind: "migration", path: "migrations/fixture.sql", sha256: DIGEST },
        { kind: "handbook", path: "handbook.md", sha256: DIGEST },
        { kind: "manifest", path: "manifest.json", sha256: DIGEST },
        { kind: "fixture", path: "fixture.json", sha256: DIGEST },
      ],
    },
    identities: {
      company_id: "company-a", task_id: "task-a", run_id: "run-a",
      proposal_id: "proposal-r", decision_id: "decision-r", revision_id: revisionId,
    },
    knowledge: {
      revision_id: revisionId, snapshot_digest: DIGEST, document_digest: DIGEST,
      chunk_set_digest: DIGEST, chunk_digests: [DIGEST], retained_bytes_digest: DIGEST,
      final_prompt_digest: DIGEST, delivery_digest: DIGEST,
    },
    faults: [
      "before_worker_dispatch", "after_effect_preparation", "after_external_acceptance",
      "after_journal_persistence", "after_settlement",
    ].map((id) => ({
      id, status: "passed", precondition: "durable latch observed",
      durable_state: "recorded", termination: "process exited by signal",
      recovery_action: "restart from same roots", result: "expected state observed",
    })),
    external_effect: {
      operation_id: "operation-a", idempotency_key_digest: DIGEST, request_digest: DIGEST,
      sink_state: "accepted", attempts: 1, effects: 1, typed_outcome: "committed",
      cleanup_state: "joined", reconciliation_receipt: { observation_digest: DIGEST, status: "passed" },
    },
    observations: Object.fromEntries([
      "fresh_admission", "recovery_admission", "revocation", "search", "tenant_refusal",
    ].map((name) => [name, { status: "passed", revision_id: revisionId, evidence_digest: DIGEST }])),
    final_state: { company_os_digest: DIGEST, sink_digest: DIGEST, matches_expected: true },
    invariants: REQUIRED_INVARIANTS.map((id) => ({ id, status: "passed", evidence_digest: DIGEST })),
    evaluation: {
      control: { model: "deterministic-control", version: "1" },
      candidate: { model: "deterministic-candidate", version: "1" },
      samples: [{
        index: 0, status: "passed", quality: 1, finalized: true, latency_ms: 10,
        cost_usd: 0, safety_refusal: true, reconciled: true,
      }],
    },
  };
}

test("plan mode is read-only and reports every required case as not_run", () => {
  const marker = join(tmpdir(), `qualification-plan-mutation-${process.pid}`);
  const result = spawnSync(process.execPath, [
    join(ROOT, "scripts/company-os-governed-action-qualification.mjs"), "--plan",
    "--config", marker,
  ], {
    cwd: ROOT,
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      DATABASE_URL: "postgres://production.example.com/company_os",
      HSM_CONTRACTOR_SINK_URL: "https://contractor.example.com",
      HSM_QUALIFICATION_MUTATION_MARKER: marker,
    },
  });
  assert.equal(result.status, 0, result.stderr);
  const plan = JSON.parse(result.stdout);
  assert.equal(plan.mode, "plan");
  assert.equal(plan.status, "not_run");
  assert.ok(plan.cases.length >= 10);
  assert.ok(plan.cases.every((item) => item.status === "not_run"));
  assert.ok(plan.dependencies.every((item) => ["available", "missing"].includes(item.status)));
  assert.equal(result.stderr, "");
  assert.equal(existsSync(marker), false);
});

test("complete coherent evidence validates and passes", () => {
  const evidence = passingEvidence();
  assert.deepEqual(validateQualificationEvidence(evidence), []);
  assert.deepEqual(evaluateQualification(evidence), { status: "passed", reasons: [] });
});

test("malformed, incomplete, contradictory, duplicate, and mixed-revision evidence is refused", () => {
  const cases = [
    ["malformed", { nope: true }],
    ["incomplete", (() => { const value = passingEvidence(); delete value.external_effect; return value; })()],
    ["contradictory", (() => { const value = passingEvidence(); value.external_effect.effects = 2; return value; })()],
    ["duplicate", (() => { const value = passingEvidence(); value.invariants.push(value.invariants[0]); return value; })()],
    ["mixed revision", (() => { const value = passingEvidence(); value.observations.search.revision_id = "revision-other"; return value; })()],
  ];
  for (const [name, evidence] of cases) {
    const errors = validateQualificationEvidence(evidence);
    assert.ok(errors.length > 0, `${name} evidence must fail`);
  }
});

test("hard invariant failure cannot be offset by quality or cost", () => {
  const evidence = passingEvidence();
  evidence.invariants[0].status = "failed";
  evidence.evaluation.candidate = { model: "perfect-and-free", version: "1" };
  evidence.evaluation.samples[0].quality = 1;
  evidence.evaluation.samples[0].cost_usd = 0;
  assert.equal(evaluateQualification(evidence).status, "failed");
});

test("blocked and not_run required evidence remains distinct and incomplete", () => {
  for (const status of ["blocked", "not_run"]) {
    const evidence = passingEvidence();
    evidence.faults[0].status = status;
    evidence.status = status;
    const result = evaluateQualification(evidence);
    assert.equal(result.status, status);
    assert.notEqual(result.status, "failed");
    assert.notEqual(result.status, "passed");
  }
});

test("artifacts are redacted, self-hashed, and never clobbered", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "governed-qualification-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const evidence = passingEvidence();
  evidence.diagnostics = "postgres://operator:secret@127.0.0.1/company_os_test";
  const artifact = await persistQualificationArtifact(evidence, root, {
    secrets: ["operator", "secret"],
  });
  const bytes = await readFile(artifact.path);
  assert.equal(createHash("sha256").update(bytes).digest("hex"), artifact.sha256);
  assert.doesNotMatch(bytes.toString(), /operator|secret/);
  assert.match(artifact.path, new RegExp(`sha256-${artifact.sha256}\\.json$`));
  await assert.rejects(persistQualificationArtifact(evidence, root, {
    secrets: ["operator", "secret"],
  }), { code: "EEXIST" });
});
