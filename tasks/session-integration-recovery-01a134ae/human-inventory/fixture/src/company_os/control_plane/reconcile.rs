use super::*;

#[derive(Debug, FromRow)]
struct ReconciliationTarget {
    task_id: Uuid,
    run_id: Option<Uuid>,
    status: String,
}

fn scoped_denial(
    envelope: &CommandEnvelope,
    projection: &Projection,
    operation_id: Uuid,
    code: &str,
    class: DenialReasonClass,
    message: impl Into<String>,
) -> CommandResult {
    let mut result = denial(envelope, projection, code, class, message);
    result.operation_id = Some(operation_id);
    result
}

pub(super) async fn request_reconciliation_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &CommandEnvelope,
    offer: &StoredOffer,
    work: &LockedWork,
    principal: &AuthenticatedCompanyAgent,
    operation_id: Uuid,
) -> Result<CommandResult, ApiError> {
    let target: ReconciliationTarget = sqlx::query_as(
        r#"SELECT task_id,run_id,status
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(envelope.company_id)
    .bind(operation_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "operation not found"))?;
    if target.task_id != envelope.work_id || target.run_id != envelope.run_id {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "reconciliation operation scope mismatch",
        ));
    }

    let current = project_locked_work_tx(
        tx,
        envelope.company_id,
        envelope.work_id,
        work,
        principal.principal_token_id,
        principal.principal_id,
        &principal.actor,
        Utc::now(),
    )
    .await
    .map_err(internal)?;
    if Utc::now() >= offer.expires_at {
        return Ok(scoped_denial(
            envelope,
            &current,
            operation_id,
            "offer_expired",
            DenialReasonClass::ExpiredOffer,
            "action offer expired; query for a fresh legal action",
        ));
    }
    if offer.terminal_generation != work.terminal_generation
        || !version_roles_equal(&offer.expected_versions.0, &current.versions)
    {
        return Ok(scoped_denial(
            envelope,
            &current,
            operation_id,
            "stale_authority_version",
            DenialReasonClass::StaleVersion,
            "authority changed after this reconciliation was offered",
        ));
    }
    if target.status != "reconciliation_required" {
        return Ok(scoped_denial(
            envelope,
            &current,
            operation_id,
            "operation_not_ambiguous",
            DenialReasonClass::Conflict,
            "the external operation no longer requires reconciliation",
        ));
    }

    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES(
               $1,$2,'control_reconciliation_requested','bead_outbox_operation',$3,$4,
               'warning','system'
           )
           RETURNING id"#,
    )
    .bind(envelope.company_id)
    .bind(&principal.actor)
    .bind(operation_id.to_string())
    .bind(SqlxJson(json!({
        "schema": CONTROL_PROTOCOL_SCHEMA,
        "command_id": envelope.command_id,
        "work_id": envelope.work_id,
        "run_id": envelope.run_id,
        "operation_id": operation_id,
        "request": "server_observed_reconciliation",
    })))
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;

    Ok(CommandResult {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: envelope.command_id,
        company_id: envelope.company_id,
        work_id: envelope.work_id,
        run_id: envelope.run_id,
        status: CommandStatus::ReconciliationRequired,
        effect: EffectState::ReconciliationRequired,
        lifecycle: current.lifecycle,
        external_transition: current.external_transition,
        receipt_id: Some(receipt_id),
        operation_id: Some(operation_id),
        versions: current.versions,
        allowed_next_actions: Vec::new(),
        reason: None,
    })
}
