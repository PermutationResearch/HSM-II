use super::*;

#[derive(serde::Deserialize)]
pub(super) struct TerminalBreakGlassBody {
    pub(super) state: String,
    pub(super) reason: String,
    pub(super) idempotency_key: String,
    pub(super) expected_run_id: Uuid,
    #[serde(default)]
    pub(super) actor: String,
}

/// Explicit exceptional authority for a linked task whose external close has
/// not settled. This is intentionally a separate operation from ordinary task
/// state PATCH and always leaves an append-only warning receipt with the exact
/// residual inconsistency.
pub(super) async fn post_task_terminal_break_glass(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<TerminalBreakGlassBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref runtime_pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(ref reconciliation_pool) = st.company_db_reconciliation else {
        return Err(no_db());
    };
    let target = match body.state.trim().to_ascii_lowercase().as_str() {
        "done" => super::super::task_terminal_settlement::TerminalTaskState::Done,
        "closed" => super::super::task_terminal_settlement::TerminalTaskState::Closed,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"break-glass state must be done or closed"})),
            ));
        }
    };
    let presented_token = headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"authenticated owner/admin principal token required"})),
            )
        })?;
    let token_hash = hash_principal_token(presented_token);

    // Authentication stamps token use on the runtime lane. Because the route
    // has only a task UUID, the SECURITY DEFINER resolver first reveals its
    // tenant solely to the exact active owner/admin token for that task. The
    // transaction is signed immediately afterward, before any ordinary RLS
    // query. The reconciliation procedure independently revalidates the token
    // after taking the canonical task lock, closing revocation races.
    let mut auth_tx = runtime_pool.begin().await.map_err(task_db_err)?;
    let company_id: Option<Uuid> =
        sqlx::query_scalar("SELECT company_resolve_task_company_for_token($1,$2)")
            .bind(task_id)
            .bind(&token_hash)
            .fetch_one(&mut *auth_tx)
            .await
            .map_err(task_db_err)?;
    let company_id = company_id.ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid, expired, revoked, or unauthorized principal token"})),
        )
    })?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *auth_tx)
        .await
        .map_err(task_db_err)?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut auth_tx, company_id, &headers, &body.actor, "operator").await?;
    require_human_task_authority_tx(&mut auth_tx, company_id, &actor, &governance).await?;
    auth_tx.commit().await.map_err(task_db_err)?;

    let mut tx =
        company_os_core::database::begin_tenant_transaction(reconciliation_pool, company_id)
            .await
            .map_err(|error| task_db_err(sqlx::Error::Protocol(error.to_string())))?;
    let outcome = super::super::task_terminal_settlement::break_glass_task_terminal_tx(
        &mut tx,
        super::super::task_terminal_settlement::TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: target,
            expected_run_id: Some(body.expected_run_id),
            actor: &actor,
            reason: &body.reason,
            idempotency_key: &body.idempotency_key,
            principal_token_hash: &token_hash,
            governance: &governance,
        },
    )
    .await
    .map_err(task_db_err)?;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(refusal) => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"linked task terminal break-glass refused",
                    "code":refusal.code(),
                })),
            ));
        }
    };
    tx.commit().await.map_err(task_db_err)?;
    if outcome.created {
        emit_task_event(
            runtime_pool,
            task_id,
            company_id,
            "state_change",
            &actor,
            json!({
                "state": target.as_str(),
                "break_glass": true,
                "receipt_id": outcome.evidence.receipt_id,
            }),
        )
        .await;
    }
    Ok((
        if outcome.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "task_id": task_id,
            "state": target.as_str(),
            "break_glass": outcome.evidence,
            "created": outcome.created,
        })),
    ))
}
