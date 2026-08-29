import assert from "node:assert/strict";
import test from "node:test";

import {
  modelAuthorityFromActiveResponse,
  validateFiveLoopArtifact,
} from "../services/company-os-mcp-server/scripts/five-loop-artifact.mjs";

test("a force-adopted lane is read from the real /models/active shape", () => {
  // This is the shape the endpoint actually returns, verbatim from a live
  // force-adopted proof tenant on 2026-08-29. The first implementation read
  // active_model as an object, which produced model_id null and forced false —
  // a force-adopted lane that would have looked merely unreadable.
  const authority = modelAuthorityFromActiveResponse({
    active_model: "openrouter/free",
    adopted_by: "operator",
    forced: true,
  });
  assert.equal(authority.model_id, "openrouter/free");
  assert.equal(authority.forced, true);
  assert.equal(authority.adopted_by, "operator");
});

test("a cleanly adopted lane reports forced false without inventing a model", () => {
  const authority = modelAuthorityFromActiveResponse({
    active_model: "qwen2.5:1.5b",
    adopted_by: "parity-gate",
    forced: false,
    parity_verdict_id: "33333333-3333-3333-3333-333333333333",
  });
  assert.equal(authority.model_id, "qwen2.5:1.5b");
  assert.equal(authority.forced, false);
  assert.equal(authority.parity_verdict_id, "33333333-3333-3333-3333-333333333333");
});

test("a nested active-model object is still understood", () => {
  const authority = modelAuthorityFromActiveResponse({
    active_model: { model_id: "openrouter/free", forced: true },
  });
  assert.equal(authority.model_id, "openrouter/free");
  assert.equal(authority.forced, true);
});

test("an absent active model yields no model id and is therefore unacceptable", () => {
  for (const input of [null, undefined, {}, { active_model: null }]) {
    const authority = modelAuthorityFromActiveResponse(input);
    assert.equal(authority.model_id, null);
    assert.equal(authority.forced, false);
    const artifact = completeArtifact();
    artifact.model_authority = authority;
    assert.equal(validateFiveLoopArtifact(artifact).ok, false);
  }
});

function completeArtifact() {
  return {
    schema: "company_os.mcp_five_loop_proof.v1",
    isolated_runtime: true,
    company_id: "11111111-1111-1111-1111-111111111111",
    projection_scope_label: "mcp-five-loop-proof-scope-abc12345",
    passed: true,
    completed_at: "2026-08-10T00:00:00.000Z",
    runtime_profile: {
      llm_provider: "ollama",
      llm_model: "qwen2.5:1.5b",
      retrieval_playbook_enabled: false,
      supervisor_playbook_enabled: false,
    },
    // A complete artifact records how the lane got its model. This fixture is
    // the clean case: adopted through the swap-parity gate, not forced.
    model_authority: {
      model_id: "qwen2.5:1.5b",
      forced: false,
      parity_verdict_id: "22222222-2222-2222-2222-222222222222",
    },
    automatic_claim_and_completion: {
      task_id: "task-1",
      run_id: "run-1",
      final_state: "closed",
      outbox_operation: { operation: { status: "applied" } },
      task_events: [{ kind: "completed" }],
    },
    crash_and_resume: {
      run_id: "run-proof",
      same_run: true,
      same_session: true,
      lease_generation_before: 1,
      lease_generation_after: 2,
      recovery_count: 1,
      recovery_receipt: {
        event_type: "execution_recovered",
        payload: { run_id: "run-proof" },
      },
    },
    sidecar_restart: {
      sidecar: "beads-outbox-executor",
      pid_before: 101,
      pid_after: 202,
      old_pid_dead: true,
      new_pid_alive: true,
      external_instance_id_before: "outbox-before",
      external_instance_id_after: "outbox-after",
      restart_count_before: 0,
      restart_count_after: 1,
      projection_pid_observed: 303,
    },
    approved_recovery: {
      failed_task_id: "task-2",
      proposal_task_id: "task-3",
      execution: { status: "applied" },
      proposal_events: [{ kind: "recovery_applied" }],
    },
    unattended_soak: {
      duration_ms: 1000,
      samples: [{ worker_supervision: { healthy: true } }],
    },
    beads_synchronization: {
      snapshot_as_of: "2026-08-10T00:00:00.000Z",
      total_links: 2,
      pages: 1,
      zero_drift: true,
      proof_beads_present: true,
      scoped_only: true,
    },
  };
}

test("an artifact that does not record its model authority cannot be accepted", () => {
  const artifact = completeArtifact();
  delete artifact.model_authority;
  const verdict = validateFiveLoopArtifact(artifact);
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.includes("model_authority_missing"));
  assert.equal(verdict.model_authority, null);
});

test("a force-adopted lane still passes but can never read as clean", () => {
  // Forcing does not compromise what this harness measures — crash recovery,
  // lease rotation, sidecar restart and projection convergence do not depend on
  // model quality — so it must not block acceptance. It must, however, be
  // impossible to read the verdict without seeing it.
  const artifact = completeArtifact();
  artifact.model_authority = { model_id: "openrouter/free", forced: true, parity_verdict_id: null };
  const verdict = validateFiveLoopArtifact(artifact);
  assert.equal(verdict.ok, true);
  assert.deepEqual(verdict.model_authority, { model_id: "openrouter/free", forced: true });
});

test("an unreadable active-model record cannot pass as adopted", () => {
  const artifact = completeArtifact();
  artifact.model_authority = { model_id: null, forced: false, unreadable: "connection refused" };
  const verdict = validateFiveLoopArtifact(artifact);
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.includes("model_authority_model_id_missing"));
});

test("a missing forced flag is not treated as unforced", () => {
  const artifact = completeArtifact();
  artifact.model_authority = { model_id: "openrouter/free" };
  const verdict = validateFiveLoopArtifact(artifact);
  assert.equal(verdict.ok, false);
  assert.ok(verdict.failures.includes("model_authority_forced_flag_missing"));
});

test("a complete five-loop artifact is independently acceptable", () => {
  const result = validateFiveLoopArtifact(completeArtifact());
  assert.deepEqual(result, {
    schema: "company_os.mcp_five_loop_acceptance.v1",
    ok: true,
    model_authority: { model_id: "qwen2.5:1.5b", forced: false },
    failures: [],
  });
});

test("a partial artifact cannot claim five-loop acceptance", () => {
  const artifact = completeArtifact();
  delete artifact.crash_and_resume;
  delete artifact.beads_synchronization;
  artifact.passed = false;
  const result = validateFiveLoopArtifact(artifact);
  assert.equal(result.ok, false);
  assert.ok(result.failures.includes("harness_did_not_pass"));
  assert.ok(result.failures.includes("phase_missing:crash_and_resume"));
  assert.ok(result.failures.includes("phase_missing:beads_synchronization"));
});

test("contradictory recovery and projection claims fail closed", () => {
  const artifact = completeArtifact();
  artifact.crash_and_resume.same_session = false;
  artifact.crash_and_resume.lease_generation_after = artifact.crash_and_resume.lease_generation_before;
  artifact.beads_synchronization.zero_drift = false;
  artifact.unattended_soak.samples[0].worker_supervision.healthy = false;
  const result = validateFiveLoopArtifact(artifact);
  assert.equal(result.ok, false);
  assert.ok(result.failures.includes("crash_session_identity_not_preserved"));
  assert.ok(result.failures.includes("crash_lease_generation_not_rotated"));
  assert.ok(result.failures.includes("projection_zero_drift_not_proven"));
  assert.ok(result.failures.includes("soak_worker_supervision_not_healthy"));
});

test("sidecar restart claims require process and health-ledger rotation", () => {
  const artifact = completeArtifact();
  artifact.sidecar_restart.pid_after = artifact.sidecar_restart.pid_before;
  artifact.sidecar_restart.old_pid_dead = false;
  artifact.sidecar_restart.external_instance_id_after = artifact.sidecar_restart.external_instance_id_before;
  artifact.sidecar_restart.restart_count_after = artifact.sidecar_restart.restart_count_before;
  const result = validateFiveLoopArtifact(artifact);
  assert.equal(result.ok, false);
  assert.ok(result.failures.includes("sidecar_pid_not_rotated"));
  assert.ok(result.failures.includes("sidecar_old_pid_still_alive"));
  assert.ok(result.failures.includes("sidecar_instance_id_not_rotated"));
  assert.ok(result.failures.includes("sidecar_restart_count_not_increased"));
});
