use super::*;

#[derive(Debug, FromRow)]
pub(super) struct StoredOffer {
    pub id: Uuid,
    pub company_id: Uuid,
    pub token_hash: String,
    pub principal_token_id: Uuid,
    pub principal_id: Uuid,
    pub work_id: Uuid,
    pub run_id: Option<Uuid>,
    pub operation: String,
    pub operation_id: Option<Uuid>,
    pub bead_id: Option<String>,
    pub terminal_generation: i64,
    pub expected_versions: SqlxJson<AuthorityVersionVector>,
    pub expires_at: chrono::DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ReplayRow {
    command_id: Uuid,
    idempotency_key: String,
    request_hash: String,
    result: SqlxJson<Value>,
    token_hash: String,
    principal_token_id: Uuid,
    principal_id: Uuid,
}

pub(super) async fn replay_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &CommandEnvelope,
    principal: &AuthenticatedCompanyAgent,
    expected_request_hash: &str,
) -> Result<Option<CommandResult>, ApiError> {
    // The caller serializes both command identities. Commands and offers are append-only.
    let rows: Vec<ReplayRow> = sqlx::query_as(
        r#"SELECT command.command_id,command.idempotency_key,command.request_hash,
                  command.result,offer.token_hash,offer.principal_token_id,offer.principal_id
           FROM company_control_commands command
           JOIN company_control_action_offers offer ON offer.id=command.offer_id
           WHERE command.command_id=$2
              OR (command.company_id=$1 AND command.idempotency_key=$3)"#,
    )
    .bind(envelope.company_id)
    .bind(envelope.command_id)
    .bind(&envelope.idempotency_key)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    if rows.is_empty() {
        return Ok(None);
    }
    if rows.len() != 1 {
        return Err(api_error(
            StatusCode::CONFLICT,
            "command identity and idempotency key resolve to different requests",
        ));
    }
    let row = &rows[0];
    if row.command_id != envelope.command_id
        || row.idempotency_key != envelope.idempotency_key
        || row.request_hash != expected_request_hash
        || row.token_hash != token_hash(&envelope.offer_token)
        || row.principal_token_id != principal.principal_token_id
        || row.principal_id != principal.principal_id
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "command replay does not exactly match the recorded request",
        ));
    }
    let result: CommandResult = serde_json::from_value(row.result.0.clone()).map_err(internal)?;
    result
        .validate()
        .map_err(|error| internal(format!("stored command result is invalid: {error:?}")))?;
    Ok(Some(result))
}

pub(super) async fn load_offer_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &CommandEnvelope,
) -> Result<StoredOffer, ApiError> {
    // The caller locks the work before checking and consuming its immutable offer.
    sqlx::query_as(
        r#"SELECT id,company_id,token_hash,principal_token_id,principal_id,
                  work_id,run_id,operation,operation_id,bead_id,terminal_generation,
                  expected_versions,expires_at
           FROM company_control_action_offers
           WHERE token_hash=$1"#,
    )
    .bind(token_hash(&envelope.offer_token))
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| api_error(StatusCode::FORBIDDEN, "invalid action offer"))
}

pub(super) async fn store_command_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &CommandEnvelope,
    offer: &StoredOffer,
    request_hash: &str,
    result: &CommandResult,
) -> Result<CommandResult, ApiError> {
    result.validate().map_err(|error| {
        internal(format!(
            "server produced invalid control command result: {error:?}"
        ))
    })?;
    let stored: SqlxJson<Value> = sqlx::query_scalar(
        r#"INSERT INTO company_control_commands(
               command_id,company_id,work_id,run_id,offer_id,idempotency_key,
               request_hash,operation,operation_id,receipt_id,result
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
           RETURNING result"#,
    )
    .bind(envelope.command_id)
    .bind(envelope.company_id)
    .bind(envelope.work_id)
    .bind(envelope.run_id)
    .bind(offer.id)
    .bind(&envelope.idempotency_key)
    .bind(request_hash)
    .bind(&offer.operation)
    .bind(result.operation_id)
    .bind(result.receipt_id)
    .bind(SqlxJson(serde_json::to_value(result).map_err(internal)?))
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    let stored: CommandResult = serde_json::from_value(stored.0).map_err(internal)?;
    stored.validate().map_err(|error| {
        internal(format!(
            "database stored invalid control command result: {error:?}"
        ))
    })?;
    Ok(stored)
}
