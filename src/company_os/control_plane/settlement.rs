use super::*;
use crate::company_os::{
    bead_correlation::close_readiness_tx,
    bead_outbox::{Operation, OutboxOperation, PrepareRequest, prepare_close_tx},
};

pub(super) async fn exact_complete_is_ready_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
    bead_id: &str,
    run_id: Uuid,
) -> Result<bool, ApiError> {
    if !close_readiness_tx(tx, company_id, bead_id)
        .await
        .map_err(internal)?
        .ready
    {
        return Ok(false);
    }
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM bead_task_correlations
               WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND run_id=$4
                 AND phase='completed' AND outcome='success' AND receipt_id IS NOT NULL
           )"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(work_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)
}

fn prepared_result(
    envelope: &CommandEnvelope,
    projection: &Projection,
    operation: &OutboxOperation,
) -> Result<CommandResult, ApiError> {
    let (status, effect, reason) = match operation.status.as_str() {
        "prepared" | "executing" => (CommandStatus::Pending, EffectState::Pending, None),
        "applied"
            if projection.lifecycle
                == company_os_api::control_plane::WorkLifecycleState::Completed
                && projection.external_transition
                    == company_os_api::control_plane::ExternalTransitionState::Settled =>
        {
            (CommandStatus::Applied, EffectState::Applied, None)
        }
        "applied" | "reconciliation_required" => (
            CommandStatus::ReconciliationRequired,
            EffectState::ReconciliationRequired,
            None,
        ),
        "refused" => (
            CommandStatus::Denied,
            EffectState::NoEffect,
            Some(refused_operation_reason()),
        ),
        other => {
            return Err(internal(format!(
                "unsupported close outbox status in control projection: {other}"
            )));
        }
    };
    Ok(CommandResult {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: envelope.command_id,
        company_id: envelope.company_id,
        work_id: envelope.work_id,
        run_id: envelope.run_id,
        status,
        effect,
        lifecycle: projection.lifecycle,
        external_transition: projection.external_transition,
        receipt_id: Some(operation.receipt_id),
        operation_id: Some(operation.id),
        versions: projection.versions.clone(),
        allowed_next_actions: Vec::new(),
        reason,
    })
}

fn preparation_denial(
    envelope: &CommandEnvelope,
    projection: &Projection,
    error: String,
) -> Result<CommandResult, ApiError> {
    let (code, class) = match error.as_str() {
        "close_offer_expired" => ("offer_expired", DenialReasonClass::ExpiredOffer),
        "task_not_found" => ("settlement_target_not_found", DenialReasonClass::NotFound),
        "invalid outbox identity" => ("invalid_settlement", DenialReasonClass::InvalidInput),
        "idempotency key is bound to a different Beads operation" => (
            "settlement_idempotency_conflict",
            DenialReasonClass::Conflict,
        ),
        message
            if message.starts_with("close refused:")
                || message.starts_with("operation refused:")
                || message == "bead_task_not_linked" =>
        {
            (
                "settlement_not_authorized",
                DenialReasonClass::AdmissionPolicy,
            )
        }
        other => return Err(internal(other)),
    };
    Ok(denial(envelope, projection, code, class, error))
}

pub(super) async fn prepare_complete_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &CommandEnvelope,
    offer: &StoredOffer,
    principal: &AuthenticatedCompanyAgent,
    projection: &Projection,
) -> Result<CommandResult, ApiError> {
    let bead_id = offer
        .bead_id
        .as_deref()
        .ok_or_else(|| internal("settlement offer is missing its sealed Bead"))?;
    let run_id = envelope
        .run_id
        .ok_or_else(|| internal("settlement offer is missing its sealed run"))?;
    let prepared = prepare_close_tx(
        tx,
        PrepareRequest {
            company_id: envelope.company_id,
            bead_id,
            task_id: envelope.work_id,
            run_id: Some(run_id),
            operation: Operation::Close,
            idempotency_key: &envelope.idempotency_key,
            actor: &principal.actor,
        },
        Some(offer.expires_at),
    )
    .await;
    match prepared {
        Ok((operation, _)) => prepared_result(envelope, projection, &operation),
        Err(error) => preparation_denial(envelope, projection, error),
    }
}
