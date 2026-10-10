use super::*;

pub(super) async fn evaluate_claim_eligibility_after_task_lock_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: &ClaimEligibilityRequest<'_>,
    task: ClaimTaskContext,
) -> Result<(), ClaimPreparationError> {
    let bead_id = request.bead_id.trim();
    let actor = request.actor.trim();

    let (existing_handoff, decision_created_at) = validate_decision_tx(tx, request).await?;
    // The task lock serializes claim preparation for this exact task. Check
    // the exact Bead scope after immutable decision provenance has been
    // validated, so a foreign decision still fails as an authorization error
    // instead of being masked by mutable operation state.
    let live_claim_exists: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM company_bead_outbox_operations
               WHERE company_id=$1 AND task_id=$2 AND bead_id=$3
                 AND operation='claim'
                 AND status IN ('prepared','executing','applied','reconciliation_required')
                 AND NOT (status='applied' AND company_world_repair_claim_historical(company_id,id))
           )"#,
    )
    .bind(request.company_id)
    .bind(request.task_id)
    .bind(bead_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    if live_claim_exists {
        return Err(ClaimPreparationError::eligibility_refusal(
            "claim_operation_active",
        ));
    }
    if existing_handoff.is_some() {
        return Err(ClaimPreparationError::conflict(
            "selection decision is bound to a different claim handoff",
        ));
    }

    if task
        .checked_out_until
        .is_some_and(|expires_at| expires_at > Utc::now())
        && task.checked_out_by.as_deref().map(str::trim) != Some(actor)
    {
        return Err(ClaimPreparationError::eligibility_refusal(
            "task_checked_out",
        ));
    }

    match super::super::task_admission::check_task_readiness_tx(
        tx,
        request.company_id,
        request.task_id,
        actor,
    )
    .await
    .map_err(ClaimPreparationError::internal)?
    {
        Ok(super::super::task_admission::TaskAdmissionKind::Fresh) => {}
        Ok(super::super::task_admission::TaskAdmissionKind::Renewal) => {
            return Err(ClaimPreparationError::eligibility_refusal("task_not_fresh"));
        }
        Err(refusal) => {
            return Err(ClaimPreparationError::eligibility_refusal(refusal.code()));
        }
    }

    // Task is already locked, preserving the canonical task -> policy -> agent
    // order for both a read-only offer evaluation and effect preparation.
    let Some(capacity) = super::super::company_capacity::lock_company_capacity_tx(
        tx,
        request.company_id,
        request.task_id,
    )
    .await
    .map_err(ClaimPreparationError::internal)?
    else {
        return Err(ClaimPreparationError::eligibility_refusal(
            "capacity_policy_missing",
        ));
    };
    if !capacity.available() {
        return Err(ClaimPreparationError::eligibility_refusal(
            "company_capacity_unavailable",
        ));
    }
    let daily_budget_cents = capacity.daily_budget_cents;

    // Same SECURITY DEFINER routine as the principal binding in
    // `claim_preparation.rs`: `FOR SHARE` requires UPDATE privilege, which
    // hsm-7pr8 slice 2 revoked from the runtime role. One routine serves both
    // sites because the predicate is identical and only the projection differs.
    let agent = sqlx::query_as::<_, AgentRow>(
        "SELECT capabilities,adapter_config,budget_monthly_cents
           FROM company_claim_principal_lock($1,$2,$3,$4)",
    )
    .bind(request.company_id)
    .bind(request.principal_token_id)
    .bind(request.principal_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    let Some(agent) = agent else {
        return Err(ClaimPreparationError::eligibility_refusal(
            "active_agent_required",
        ));
    };
    let unresolved = super::super::capability_integrity::unresolved_required_capability_refs_tx(
        tx,
        request.company_id,
        &task.capability_refs.0,
    )
    .await
    .map_err(ClaimPreparationError::internal)?;
    if !unresolved.is_empty() {
        return Err(ClaimPreparationError::eligibility_refusal(
            "required_capability_unresolved",
        ));
    }
    let required = required_skills(&task.capability_refs.0);
    let available = agent_skills(agent.capabilities.as_deref(), &agent.adapter_config.0);
    if !required.is_subset(&available) {
        return Err(ClaimPreparationError::eligibility_refusal(
            "required_skill_unavailable",
        ));
    }

    let linked: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM bead_task_correlations
           WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND phase='linked')"#,
    )
    .bind(request.company_id)
    .bind(bead_id)
    .bind(request.task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    if !linked {
        return Err(ClaimPreparationError::eligibility_refusal(
            "bead_task_not_linked",
        ));
    }

    // This is intentionally identical to record_bead_evidence's advisory key.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(bead_id)
        .execute(&mut **tx)
        .await
        .map_err(ClaimPreparationError::internal)?;
    let evidence: Option<(DateTime<Utc>, DateTime<Utc>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT captured_at,expires_at,gate_summary
           FROM company_flywheel_bead_evidence
           WHERE company_id=$1 AND task_id=$2 AND bead_id=$3
           ORDER BY captured_at DESC,id DESC LIMIT 1
           FOR SHARE"#,
    )
    .bind(request.company_id)
    .bind(request.task_id)
    .bind(bead_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    let Some((captured_at, expires_at, gates)) = evidence else {
        return Err(ClaimPreparationError::eligibility_refusal(
            "beads_evidence_missing",
        ));
    };
    if expires_at <= Utc::now()
        || gates.0.get("all_required_passed").and_then(Value::as_bool) != Some(true)
        || gates.0.get("critical").and_then(Value::as_i64) != Some(0)
    {
        let reason = if decision_created_at.is_some_and(|created_at| captured_at > created_at) {
            "beads_evidence_superseded"
        } else {
            "beads_evidence_not_current"
        };
        return Err(ClaimPreparationError::eligibility_refusal(reason));
    }

    // Claim offers carry no monetary estimate, so they cannot reserve spend.
    // These are current-spend gates under the policy mutex; trusted execution
    // must call preparation and therefore re-evaluate them before any effect.
    let daily_spend_cents: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(round(sum(amount)*100),0)::bigint FROM spend_events
           WHERE company_id=$1 AND created_at >= date_trunc('day',now())"#,
    )
    .bind(request.company_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(ClaimPreparationError::internal)?;
    if daily_budget_cents.is_some_and(|limit| daily_spend_cents >= limit) {
        return Err(ClaimPreparationError::eligibility_refusal(
            "company_daily_budget_exhausted",
        ));
    }

    let agent_spend = super::super::spend_identity::monthly_agent_spend_tx(
        tx,
        request.company_id,
        request.principal_id,
    )
    .await
    .map_err(ClaimPreparationError::internal)?;
    // A NULL / non-positive agent budget inherits the company default; it is
    // never an unbounded claim.
    let agent_cap = super::super::spend_identity::effective_monthly_cap_for_budget_tx(
        tx,
        request.company_id,
        agent.budget_monthly_cents,
    )
    .await
    .map_err(ClaimPreparationError::internal)?;
    if agent_spend.unresolved_events > 0 {
        return Err(ClaimPreparationError::eligibility_refusal(
            "agent_spend_identity_unresolved",
        ));
    }
    if agent_spend.spend_cents >= agent_cap.cents {
        return Err(ClaimPreparationError::eligibility_refusal(
            "agent_monthly_budget_exhausted",
        ));
    }

    Ok(())
}

/// Evaluate current selector-neutral claim legality without persisting a
/// refusal, allocating an idempotency key, or creating an outbox operation.
/// The transaction retains the same task-first locks as preparation, so callers
/// can safely derive a short-lived legal-action offer from this result.
pub(crate) async fn evaluate_claim_eligibility_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: ClaimEligibilityRequest<'_>,
) -> Result<(), ClaimPreparationError> {
    let bead_id = request.bead_id.trim();
    if bead_id.is_empty() || bead_id.len() > 128 {
        return Err(ClaimPreparationError::BadRequest("invalid bead_id"));
    }
    if request.actor.trim().is_empty() {
        return Err(ClaimPreparationError::BadRequest("bounded actor required"));
    }
    let task = lock_claim_task_tx(tx, request.company_id, request.task_id).await?;
    evaluate_claim_eligibility_after_task_lock_tx(tx, &request, task).await
}
