use super::*;

pub(super) async fn post_operation_status_query(
    state: &ConsoleState,
    headers: &HeaderMap,
    envelope: &QueryEnvelope,
    operation_id: Uuid,
) -> Result<Json<QueryResultEnvelope>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = begin_control_tx(pool, envelope.company_id).await?;
    precheck_company_agent_principal_tx(&mut tx, envelope.company_id, headers).await?;
    let task_id: Uuid = sqlx::query_scalar(
        r#"SELECT task_id
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(envelope.company_id)
    .bind(operation_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "operation not found"))?;
    let work = lock_work_tx(&mut tx, envelope.company_id, task_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "operation work not found"))?;
    let principal =
        require_company_agent_principal_tx(&mut tx, envelope.company_id, headers).await?;
    let operation: StoredOperationStatus = sqlx::query_as(
        r#"SELECT id,task_id,run_id,bead_id,operation,status,receipt_id,updated_at
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND id=$2 AND task_id=$3
           FOR SHARE"#,
    )
    .bind(envelope.company_id)
    .bind(operation_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "operation not found"))?;
    let evaluated_at = Utc::now();
    let projection = project_locked_work_tx(
        &mut tx,
        envelope.company_id,
        task_id,
        &work,
        principal.principal_token_id,
        principal.principal_id,
        &principal.actor,
        evaluated_at,
    )
    .await
    .map_err(internal)?;
    let command_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT command_id
           FROM company_control_commands
           WHERE company_id=$1 AND operation_id=$2
           ORDER BY created_at DESC,command_id DESC
           LIMIT 1"#,
    )
    .bind(envelope.company_id)
    .bind(operation.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let control_operation = match operation.operation.as_str() {
        "claim" => ControlOperation::ClaimWork,
        "close" => ControlOperation::SettleWork,
        other => return Err(internal(format!("unsupported outbox operation: {other}"))),
    };
    let (effect, reason) = match operation.status.as_str() {
        "prepared" | "executing" => (EffectState::Pending, None),
        "reconciliation_required" => (EffectState::ReconciliationRequired, None),
        "refused" => (EffectState::NoEffect, Some(refused_operation_reason())),
        "applied"
            if matches!(
                projection.external_transition,
                company_os_api::control_plane::ExternalTransitionState::NotLinked
                    | company_os_api::control_plane::ExternalTransitionState::ClaimSettled
                    | company_os_api::control_plane::ExternalTransitionState::Settled
            ) =>
        {
            (EffectState::Applied, None)
        }
        "applied" => (EffectState::ReconciliationRequired, None),
        other => return Err(internal(format!("unsupported outbox status: {other}"))),
    };
    let result = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: envelope.request_id,
        company_id: envelope.company_id,
        versions: projection.versions.clone(),
        freshness: projection.freshness.clone(),
        omissions: Vec::new(),
        window: None,
        allowed_action_offers: offers::reconciliation_offers_tx(
            &mut tx,
            envelope,
            &work,
            &operation,
            &projection,
            &principal,
        )
        .await?,
        result: ControlQueryResult::OperationStatus(OperationStatus {
            operation_id: operation.id,
            command_id,
            work_id: operation.task_id,
            run_id: operation.run_id,
            operation: control_operation,
            effect,
            lifecycle: projection.lifecycle,
            external_transition: projection.external_transition,
            receipt_id: Some(operation.receipt_id),
            reason,
            updated_at: operation.updated_at,
        }),
    };
    result.validate().map_err(|error| {
        internal(format!(
            "server produced invalid operation status: {error:?}"
        ))
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(result))
}
