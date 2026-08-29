// `br` enforces a 50-character label limit. The fixed prefix is 26 chars,
// leaving at most 24 characters for the unique suffix.
const SCOPE_LABEL = /^mcp-five-loop-proof-scope-[a-z0-9-]{8,24}$/;

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function nonEmptyString(value) {
  return typeof value === "string" && value.trim().length > 0;
}

function presentObject(value) {
  return isObject(value) && Object.keys(value).length > 0;
}

function phase(failures, value, name) {
  if (!presentObject(value)) {
    failures.push(`phase_missing:${name}`);
    return null;
  }
  return value;
}

/**
 * Map a GET /models/active response into the artifact's model_authority record.
 *
 * The endpoint returns the adopted model as a STRING with `forced` alongside it
 * — `{active_model: "openrouter/free", adopted_by: "operator", forced: true}` —
 * not as a nested object. Reading it as an object silently yields a null
 * model_id and `forced: false`, which is precisely the "looks clean, was
 * forced" artifact this record exists to prevent. Both shapes are handled so a
 * future response change cannot quietly reintroduce that.
 */
export function modelAuthorityFromActiveResponse(active) {
  const record = isObject(active) ? active : {};
  const nested = isObject(record.active_model) ? record.active_model : null;
  const modelId = typeof record.active_model === "string" && record.active_model.length > 0
    ? record.active_model
    : (nested?.model_id ?? null);
  return {
    model_id: modelId,
    forced: record.forced === true || nested?.forced === true,
    adopted_by: record.adopted_by ?? nested?.adopted_by ?? null,
    parity_verdict_id: record.parity_verdict_id ?? nested?.parity_verdict_id ?? null,
  };
}

export function validateFiveLoopArtifact(artifact) {
  const failures = [];
  if (!isObject(artifact)) {
    return { schema: "company_os.mcp_five_loop_acceptance.v1", ok: false, failures: ["artifact_not_object"] };
  }
  if (artifact.schema !== "company_os.mcp_five_loop_proof.v1") failures.push("schema_mismatch");
  if (artifact.isolated_runtime !== true) failures.push("isolated_runtime_required");
  if (!nonEmptyString(artifact.company_id)) failures.push("company_id_missing");
  if (!SCOPE_LABEL.test(artifact.projection_scope_label ?? "")) failures.push("projection_scope_label_invalid");
  if (artifact.passed !== true) failures.push("harness_did_not_pass");
  if (!nonEmptyString(artifact.completed_at)) failures.push("completed_at_missing");
  if (!presentObject(artifact.runtime_profile)) failures.push("runtime_profile_missing");

  // Unattended native dispatch refuses a company with no adopted model, and a
  // clean proof tenant cannot earn eval evidence, so the only way this harness
  // reaches dispatch today is a force=true adoption (hsm-ojr2). A forced lane may
  // still prove what this harness measures — crash recovery, lease rotation,
  // sidecar restart, projection convergence do not depend on model quality — but
  // it must never READ as clean. Absence of the record is a failure; a truthful
  // `forced: true` is not.
  if (!presentObject(artifact.model_authority)) {
    failures.push("model_authority_missing");
  } else {
    if (!nonEmptyString(artifact.model_authority.model_id)) failures.push("model_authority_model_id_missing");
    if (typeof artifact.model_authority.forced !== "boolean") failures.push("model_authority_forced_flag_missing");
  }

  const automatic = phase(failures, artifact.automatic_claim_and_completion, "automatic_claim_and_completion");
  if (automatic) {
    if (!nonEmptyString(artifact.automatic_claim_and_completion.task_id)) failures.push("automatic_task_id_missing");
    if (!nonEmptyString(artifact.automatic_claim_and_completion.run_id)) failures.push("automatic_run_id_missing");
    if (!['done', 'closed'].includes(artifact.automatic_claim_and_completion.final_state)) {
      failures.push("automatic_terminal_state_missing");
    }
    if (!presentObject(artifact.automatic_claim_and_completion.outbox_operation)) failures.push("automatic_outbox_readback_missing");
    if (!Array.isArray(artifact.automatic_claim_and_completion.task_events)) failures.push("automatic_task_events_missing");
  }

  const crash = phase(failures, artifact.crash_and_resume, "crash_and_resume");
  if (crash) {
    if (crash.same_run !== true) failures.push("crash_run_identity_not_preserved");
    if (crash.same_session !== true) failures.push("crash_session_identity_not_preserved");
    if (crash.lease_generation_before == null || crash.lease_generation_after == null) {
      failures.push("crash_lease_generations_missing");
    } else if (crash.lease_generation_before === crash.lease_generation_after) {
      failures.push("crash_lease_generation_not_rotated");
    }
    if (!Number.isInteger(crash.recovery_count) || crash.recovery_count < 1) failures.push("crash_recovery_count_missing");
    if (crash.recovery_receipt?.event_type !== "execution_recovered"
      || crash.recovery_receipt?.payload?.run_id !== crash.run_id) {
      failures.push("crash_recovery_receipt_missing");
    }
  }

  const sidecar = phase(failures, artifact.sidecar_restart, "sidecar_restart");
  if (sidecar) {
    if (sidecar.sidecar !== "beads-outbox-executor") failures.push("sidecar_identity_invalid");
    if (!Number.isInteger(sidecar.pid_before) || !Number.isInteger(sidecar.pid_after)) {
      failures.push("sidecar_pids_missing");
    } else if (sidecar.pid_before === sidecar.pid_after) {
      failures.push("sidecar_pid_not_rotated");
    }
    if (sidecar.old_pid_dead !== true) failures.push("sidecar_old_pid_still_alive");
    if (sidecar.new_pid_alive !== true) failures.push("sidecar_new_pid_not_alive");
    if (!nonEmptyString(sidecar.external_instance_id_before) || !nonEmptyString(sidecar.external_instance_id_after)) {
      failures.push("sidecar_instance_ids_missing");
    } else if (sidecar.external_instance_id_before === sidecar.external_instance_id_after) {
      failures.push("sidecar_instance_id_not_rotated");
    }
    if (!Number.isInteger(sidecar.restart_count_before) || !Number.isInteger(sidecar.restart_count_after)) {
      failures.push("sidecar_restart_counts_missing");
    } else if (sidecar.restart_count_after <= sidecar.restart_count_before) {
      failures.push("sidecar_restart_count_not_increased");
    }
    if (!Number.isInteger(sidecar.projection_pid_observed)) failures.push("projection_sidecar_pid_missing");
  }

  const recovery = phase(failures, artifact.approved_recovery, "approved_recovery");
  if (recovery) {
    if (!nonEmptyString(recovery.failed_task_id)) failures.push("recovery_failed_task_id_missing");
    if (!nonEmptyString(recovery.proposal_task_id)) failures.push("recovery_proposal_task_id_missing");
    if (!presentObject(recovery.execution)) failures.push("recovery_execution_readback_missing");
    if (!Array.isArray(recovery.proposal_events)) failures.push("recovery_proposal_events_missing");
  }

  const soak = phase(failures, artifact.unattended_soak, "unattended_soak");
  if (soak) {
    if (!Number.isFinite(soak.duration_ms) || soak.duration_ms <= 0) failures.push("soak_duration_missing");
    if (!Array.isArray(soak.samples) || soak.samples.length === 0) {
      failures.push("soak_samples_missing");
    } else if (soak.samples.some((sample) => sample?.worker_supervision?.healthy !== true)) {
      failures.push("soak_worker_supervision_not_healthy");
    }
  }

  const synchronization = phase(failures, artifact.beads_synchronization, "beads_synchronization");
  if (synchronization) {
    if (!nonEmptyString(synchronization.snapshot_as_of)) failures.push("projection_snapshot_missing");
    if (!Number.isInteger(synchronization.total_links) || synchronization.total_links < 1) failures.push("projection_link_count_missing");
    if (!Number.isInteger(synchronization.pages) || synchronization.pages < 1) failures.push("projection_pages_missing");
    if (synchronization.zero_drift !== true) failures.push("projection_zero_drift_not_proven");
    if (synchronization.proof_beads_present !== true) failures.push("proof_beads_missing_from_projection");
    if (synchronization.scoped_only !== true) failures.push("projection_scope_not_exclusive");
  }

  failures.sort();
  return {
    schema: "company_os.mcp_five_loop_acceptance.v1",
    ok: failures.length === 0,
    // Surfaced beside `ok` so a reader cannot see a green acceptance without
    // also seeing whether the lane's model was force-adopted. Anything citing
    // this acceptance must carry the same fact.
    model_authority: presentObject(artifact.model_authority)
      ? {
        model_id: artifact.model_authority.model_id ?? null,
        forced: artifact.model_authority.forced === true,
      }
      : null,
    failures,
  };
}
