//! Durable prepare/commit/verify settlement for universal extension effects.
//!
//! External systems cannot join a Company OS Postgres transaction. This
//! module therefore records authorization and prepared intent before the
//! external call, then settles the observed outcome through an explicit state
//! machine. Unknown outcomes become `reconciliation_required`; they are never
//! represented as retryable work.

use chrono::{DateTime, Utc};
use hsm_api_contract::extension::{
    canonical_input_digest, canonical_json_bytes, CapabilityToken, EffectClass, ExtensionEffect,
    ExtensionEffectState,
};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

use super::extension_trust::{
    verify_capability_token, verify_capability_token_tx, CapabilityTokenContext,
    ExtensionTrustError,
};

pub const MAX_EFFECT_ENVELOPE_BYTES: usize = 256 * 1024;
pub const MAX_RECONCILIATION_RESULTS: i64 = 500;

#[derive(Debug)]
pub enum ExtensionEffectError {
    Db(sqlx::Error),
    Refused(String),
    Invalid(String),
    Conflict(String),
}

impl std::fmt::Display for ExtensionEffectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(f, "extension effect database error: {error}"),
            Self::Refused(reason) => write!(f, "extension effect refused: {reason}"),
            Self::Invalid(reason) => write!(f, "extension effect invalid: {reason}"),
            Self::Conflict(reason) => write!(f, "extension effect conflict: {reason}"),
        }
    }
}

impl std::error::Error for ExtensionEffectError {}

impl From<sqlx::Error> for ExtensionEffectError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

impl From<ExtensionTrustError> for ExtensionEffectError {
    fn from(error: ExtensionTrustError) -> Self {
        Self::Refused(error.to_string())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEffectOperation {
    pub envelope: ExtensionEffect,
    pub state_version: i64,
    pub latest_receipt_id: Uuid,
    pub prepared_at: DateTime<Utc>,
    pub committed_at: Option<DateTime<Utc>>,
    pub terminal_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ExtensionEffectDbRow {
    effect_envelope: SqlxJson<Value>,
    state_version: i64,
    latest_receipt_id: Uuid,
    prepared_at: DateTime<Utc>,
    committed_at: Option<DateTime<Utc>>,
    terminal_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
}

fn effect_name(effect: EffectClass) -> &'static str {
    match effect {
        EffectClass::Pure => "pure",
        EffectClass::ReadOnly => "read_only",
        EffectClass::LocalArtifact => "local_artifact",
        EffectClass::DatabaseMutation => "database_mutation",
        EffectClass::WorkspaceMutation => "workspace_mutation",
        EffectClass::ExternalMutation => "external_mutation",
        EffectClass::FinancialEffect => "financial_effect",
        EffectClass::CommunicationEffect => "communication_effect",
        EffectClass::IdentityOrPermissionChange => "identity_or_permission_change",
        EffectClass::DestructiveEffect => "destructive_effect",
    }
}

fn state_name(state: ExtensionEffectState) -> &'static str {
    match state {
        ExtensionEffectState::Prepared => "prepared",
        ExtensionEffectState::Committed => "committed",
        ExtensionEffectState::Verified => "verified",
        ExtensionEffectState::ReconciliationRequired => "reconciliation_required",
        ExtensionEffectState::Failed => "failed",
    }
}

fn state_action(state: ExtensionEffectState) -> &'static str {
    match state {
        ExtensionEffectState::Prepared => "authored_extension_effect_prepared",
        ExtensionEffectState::Committed => "authored_extension_effect_committed",
        ExtensionEffectState::Verified => "authored_extension_effect_verified",
        ExtensionEffectState::ReconciliationRequired => {
            "authored_extension_effect_reconciliation_required"
        }
        ExtensionEffectState::Failed => "authored_extension_effect_failed",
    }
}

fn operation_from_row(
    row: ExtensionEffectDbRow,
) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
    let envelope =
        serde_json::from_value::<ExtensionEffect>(row.effect_envelope.0).map_err(|error| {
            ExtensionEffectError::Invalid(format!("stored effect envelope: {error}"))
        })?;
    envelope
        .validate()
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    Ok(ExtensionEffectOperation {
        envelope,
        state_version: row.state_version,
        latest_receipt_id: row.latest_receipt_id,
        prepared_at: row.prepared_at,
        committed_at: row.committed_at,
        terminal_at: row.terminal_at,
        updated_at: row.updated_at,
    })
}

fn validate_envelope(effect: &ExtensionEffect) -> Result<(), ExtensionEffectError> {
    effect
        .validate()
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    let value = serde_json::to_value(effect)
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    if canonical_json_bytes(&value).len() > MAX_EFFECT_ENVELOPE_BYTES {
        return Err(ExtensionEffectError::Invalid(format!(
            "effect envelope exceeds {MAX_EFFECT_ENVELOPE_BYTES} canonical bytes"
        )));
    }
    Ok(())
}

fn validate_envelope_scope(
    context: CapabilityTokenContext,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
) -> Result<(), ExtensionEffectError> {
    if effect.company_id != context.company_id
        || effect.task_id != context.task_id
        || effect.run_id != context.run_id
    {
        return Err(ExtensionEffectError::Refused(
            "effect envelope does not match the authenticated tenant/task/run scope".into(),
        ));
    }
    if effect.extension_id != token.extension_id
        || effect.extension_version != token.extension_version
    {
        return Err(ExtensionEffectError::Refused(
            "effect envelope does not match the capability-token audience".into(),
        ));
    }
    if !token.authorizes(&effect.capability, effect.effect, &effect.resource) {
        return Err(ExtensionEffectError::Refused(format!(
            "capability token does not grant `{}` / `{}` for the requested resource",
            effect.capability,
            effect_name(effect.effect),
        )));
    }
    Ok(())
}

async fn authorize_effect(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
) -> Result<(), ExtensionEffectError> {
    validate_envelope(effect)?;
    validate_envelope_scope(context, token, effect)?;
    verify_capability_token(pool, context, token, Utc::now()).await?;
    let row_matches: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM company_extensions
                WHERE id=$1 AND company_id=$2
                  AND extension_id=$3 AND version=$4
           )"#,
    )
    .bind(extension_row_id)
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(&token.extension_version)
    .fetch_one(pool)
    .await?;
    if !row_matches {
        return Err(ExtensionEffectError::Refused(
            "capability token extension identity does not match the effect authority row".into(),
        ));
    }
    Ok(())
}

async fn authorize_effect_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
) -> Result<(), ExtensionEffectError> {
    verify_capability_token_tx(tx, extension_row_id, context, token, Utc::now()).await?;
    validate_envelope_scope(context, token, effect)?;
    Ok(())
}

fn receipt_payload(
    token: &CapabilityToken,
    effect: &ExtensionEffect,
    state_version: i64,
) -> Result<Value, ExtensionEffectError> {
    let envelope = serde_json::to_value(effect)
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    Ok(json!({
        "schema": "hsm.company_os.extension_effect_receipt.v1",
        "token_id": token.token_id,
        "operation_id": effect.operation_id,
        "extension_id": effect.extension_id,
        "extension_version": effect.extension_version,
        "invocation_id": effect.invocation_id,
        "capability": effect.capability,
        "effect": effect_name(effect.effect),
        "resource_scope_digest": canonical_input_digest(&json!(&effect.resource)),
        "state": state_name(effect.state),
        "state_version": state_version,
        "idempotency_key_digest": canonical_input_digest(&json!(effect.idempotency_key)),
        "input_digest": effect.input_digest,
        "effect_envelope_digest": canonical_input_digest(&envelope),
        "prepared_effect_digest": canonical_input_digest(&effect.prepared_effect),
        "verification_digest": canonical_input_digest(&effect.verification),
        "failure_digest": canonical_input_digest(&effect.failure),
        "external_reference_present": effect.external_reference.is_some(),
        "raw_effect_data_excluded": true,
    }))
}

async fn append_effect_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
    state_version: i64,
) -> Result<Uuid, ExtensionEffectError> {
    let receipt_id = sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id, actor, origin, action, subject_type, subject_id, payload)
           VALUES ($1, 'extension_host', 'system', $2,
                   'company_extension_effect', $3, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(state_action(effect.state))
    .bind(effect.operation_id.to_string())
    .bind(receipt_payload(token, effect, state_version)?)
    .fetch_one(&mut **tx)
    .await?;
    Ok(receipt_id)
}

async fn load_operation_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    extension_row_id: Uuid,
    operation_id: Uuid,
) -> Result<Option<ExtensionEffectOperation>, ExtensionEffectError> {
    let row = sqlx::query_as::<_, ExtensionEffectDbRow>(
        r#"SELECT event.effect_envelope, operation.state_version,
                  operation.latest_receipt_id, operation.prepared_at,
                  operation.committed_at, operation.terminal_at, operation.updated_at
             FROM company_extension_effect_operations operation
             JOIN company_extension_effect_events event
               ON event.company_id=operation.company_id
              AND event.operation_id=operation.operation_id
              AND event.sequence=operation.state_version
            WHERE operation.company_id=$1
              AND operation.extension_row_id=$2
              AND operation.operation_id=$3
            FOR UPDATE OF operation"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(operation_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(operation_from_row).transpose()
}

/// Persist prepared intent before an irreversible extension call. Replaying
/// the exact initial envelope is idempotent and returns the operation's current
/// state; reusing the key with a different identity fails closed.
pub async fn prepare_effect_operation(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    mut effect: ExtensionEffect,
) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
    effect.input_digest.make_ascii_lowercase();
    if effect.state != ExtensionEffectState::Prepared {
        return Err(ExtensionEffectError::Invalid(
            "a new effect operation must begin in prepared state".into(),
        ));
    }
    authorize_effect(pool, context, extension_row_id, token, &effect).await?;

    let mut tx = pool.begin().await?;
    authorize_effect_tx(&mut tx, context, extension_row_id, token, &effect).await?;
    let lock_key = format!(
        "{}\u{1f}{}\u{1f}{}",
        context.company_id, effect.extension_id, effect.idempotency_key
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(lock_key)
        .execute(&mut *tx)
        .await?;

    let existing_operation_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT operation_id
             FROM company_extension_effect_operations
            WHERE company_id=$1 AND extension_id=$2 AND idempotency_key=$3
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(&effect.extension_id)
    .bind(&effect.idempotency_key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing_operation_id) = existing_operation_id {
        let initial: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT effect_envelope
                 FROM company_extension_effect_events
                WHERE company_id=$1 AND operation_id=$2 AND sequence=1"#,
        )
        .bind(context.company_id)
        .bind(existing_operation_id)
        .fetch_one(&mut *tx)
        .await?;
        let initial = serde_json::from_value::<ExtensionEffect>(initial.0).map_err(|error| {
            ExtensionEffectError::Invalid(format!("stored initial effect envelope: {error}"))
        })?;
        if initial != effect {
            return Err(ExtensionEffectError::Conflict(
                "idempotency key is already bound to a different prepared envelope".into(),
            ));
        }
        let operation = load_operation_tx(
            &mut tx,
            context.company_id,
            extension_row_id,
            existing_operation_id,
        )
        .await?
        .ok_or_else(|| {
            ExtensionEffectError::Invalid(
                "effect operation exists without its current event projection".into(),
            )
        })?;
        tx.commit().await?;
        return Ok(operation);
    }

    let receipt_id = append_effect_receipt(&mut tx, context.company_id, token, &effect, 1).await?;
    let effect_json = serde_json::to_value(&effect)
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    let timestamps = sqlx::query_as::<
        _,
        (
            DateTime<Utc>,
            Option<DateTime<Utc>>,
            Option<DateTime<Utc>>,
            DateTime<Utc>,
        ),
    >(
        r#"INSERT INTO company_extension_effect_operations
               (operation_id, company_id, extension_row_id, extension_id,
                extension_version, principal_id, task_id, run_id, invocation_id,
                capability, effect, resource_scope, idempotency_key, input_digest, state,
                state_version, prepared_effect, verification, failure,
                latest_receipt_id, prepared_at, updated_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,'prepared',1,
                   $15,'{}'::jsonb,'{}'::jsonb,$16,$17,$17)
           RETURNING prepared_at, committed_at, terminal_at, updated_at"#,
    )
    .bind(effect.operation_id)
    .bind(context.company_id)
    .bind(extension_row_id)
    .bind(&effect.extension_id)
    .bind(&effect.extension_version)
    .bind(context.principal_id)
    .bind(context.task_id)
    .bind(context.run_id)
    .bind(effect.invocation_id)
    .bind(&effect.capability)
    .bind(effect_name(effect.effect))
    .bind(SqlxJson(json!(&effect.resource)))
    .bind(&effect.idempotency_key)
    .bind(&effect.input_digest)
    .bind(SqlxJson(effect.prepared_effect.clone()))
    .bind(receipt_id)
    .bind(effect.occurred_at)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO company_extension_effect_events
               (company_id, operation_id, sequence, state, effect_envelope, receipt_id,
                created_at)
           VALUES ($1,$2,1,'prepared',$3,$4,$5)"#,
    )
    .bind(context.company_id)
    .bind(effect.operation_id)
    .bind(SqlxJson(effect_json))
    .bind(receipt_id)
    .bind(effect.occurred_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ExtensionEffectOperation {
        envelope: effect,
        state_version: 1,
        latest_receipt_id: receipt_id,
        prepared_at: timestamps.0,
        committed_at: timestamps.1,
        terminal_at: timestamps.2,
        updated_at: timestamps.3,
    })
}

/// Advance one effect through the only allowed settlement transitions. The
/// expected version is a CAS fence; terminal states cannot be rewritten.
pub async fn transition_effect_operation(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    expected_state_version: i64,
    mut effect: ExtensionEffect,
) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
    effect.input_digest.make_ascii_lowercase();
    if expected_state_version < 1 || effect.state == ExtensionEffectState::Prepared {
        return Err(ExtensionEffectError::Invalid(
            "effect transition requires a positive expected version and a non-prepared target"
                .into(),
        ));
    }
    authorize_effect(pool, context, extension_row_id, token, &effect).await?;
    let mut tx = pool.begin().await?;
    authorize_effect_tx(&mut tx, context, extension_row_id, token, &effect).await?;
    let current = load_operation_tx(
        &mut tx,
        context.company_id,
        extension_row_id,
        effect.operation_id,
    )
    .await?
    .ok_or_else(|| ExtensionEffectError::Conflict("effect operation does not exist".into()))?;
    if current.state_version != expected_state_version {
        return Err(ExtensionEffectError::Conflict(format!(
            "expected state version {expected_state_version}, current version is {}",
            current.state_version
        )));
    }
    effect
        .validate_transition_from(&current.envelope)
        .map_err(|error| ExtensionEffectError::Conflict(error.to_string()))?;
    let next_version = expected_state_version
        .checked_add(1)
        .ok_or_else(|| ExtensionEffectError::Invalid("effect state version overflow".into()))?;
    let receipt_id =
        append_effect_receipt(&mut tx, context.company_id, token, &effect, next_version).await?;
    let state = state_name(effect.state);
    let effect_json = serde_json::to_value(&effect)
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    let timestamps = sqlx::query_as::<
        _,
        (
            DateTime<Utc>,
            Option<DateTime<Utc>>,
            Option<DateTime<Utc>>,
            DateTime<Utc>,
        ),
    >(
        r#"UPDATE company_extension_effect_operations
              SET state=$4,
                  state_version=$5,
                  external_reference=$6,
                  verification=$7,
                  failure=$8,
                  latest_receipt_id=$9,
                  committed_at=CASE
                      WHEN $4 IN ('committed','verified')
                      THEN COALESCE(committed_at,$10)
                      ELSE committed_at
                  END,
                  terminal_at=CASE WHEN $4 IN ('verified','failed') THEN $10 ELSE NULL END,
                  updated_at=clock_timestamp()
            WHERE company_id=$1 AND extension_row_id=$2 AND operation_id=$3
              AND state_version=$11
        RETURNING prepared_at, committed_at, terminal_at, updated_at"#,
    )
    .bind(context.company_id)
    .bind(extension_row_id)
    .bind(effect.operation_id)
    .bind(state)
    .bind(next_version)
    .bind(&effect.external_reference)
    .bind(SqlxJson(effect.verification.clone()))
    .bind(SqlxJson(effect.failure.clone()))
    .bind(receipt_id)
    .bind(effect.occurred_at)
    .bind(expected_state_version)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ExtensionEffectError::Conflict("effect operation changed concurrently".into())
    })?;
    sqlx::query(
        r#"INSERT INTO company_extension_effect_events
               (company_id, operation_id, sequence, state, effect_envelope, receipt_id,
                created_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
    )
    .bind(context.company_id)
    .bind(effect.operation_id)
    .bind(next_version)
    .bind(state)
    .bind(SqlxJson(effect_json))
    .bind(receipt_id)
    .bind(effect.occurred_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ExtensionEffectOperation {
        envelope: effect,
        state_version: next_version,
        latest_receipt_id: receipt_id,
        prepared_at: timestamps.0,
        committed_at: timestamps.1,
        terminal_at: timestamps.2,
        updated_at: timestamps.3,
    })
}

/// Read one operation through the same tenant and token boundary used for
/// writes. No cross-extension operation ID oracle is exposed.
pub async fn get_effect_operation(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    operation_id: Uuid,
) -> Result<Option<ExtensionEffectOperation>, ExtensionEffectError> {
    verify_capability_token(pool, context, token, Utc::now()).await?;
    let row = sqlx::query_as::<_, ExtensionEffectDbRow>(
        r#"SELECT event.effect_envelope, operation.state_version,
                  operation.latest_receipt_id, operation.prepared_at,
                  operation.committed_at, operation.terminal_at, operation.updated_at
             FROM company_extension_effect_operations operation
             JOIN company_extension_effect_events event
               ON event.company_id=operation.company_id
              AND event.operation_id=operation.operation_id
              AND event.sequence=operation.state_version
            WHERE operation.company_id=$1 AND operation.extension_row_id=$2
              AND operation.extension_id=$3 AND operation.operation_id=$4"#,
    )
    .bind(context.company_id)
    .bind(extension_row_id)
    .bind(&token.extension_id)
    .bind(operation_id)
    .fetch_optional(pool)
    .await?;
    let operation = row.map(operation_from_row).transpose()?;
    if let Some(operation) = &operation {
        validate_envelope_scope(context, token, &operation.envelope)?;
    }
    Ok(operation)
}

/// Bounded queue for manual/provider reconciliation. Only capabilities in the
/// current token are returned, and the operation remains in its hold state
/// until an explicit transition records new evidence.
pub async fn list_reconciliation_required(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    limit: i64,
) -> Result<Vec<ExtensionEffectOperation>, ExtensionEffectError> {
    verify_capability_token(pool, context, token, Utc::now()).await?;
    let rows = sqlx::query_as::<_, ExtensionEffectDbRow>(
        r#"SELECT event.effect_envelope, operation.state_version,
                  operation.latest_receipt_id, operation.prepared_at,
                  operation.committed_at, operation.terminal_at, operation.updated_at
             FROM company_extension_effect_operations operation
             JOIN company_extension_effect_events event
               ON event.company_id=operation.company_id
              AND event.operation_id=operation.operation_id
              AND event.sequence=operation.state_version
            WHERE operation.company_id=$1 AND operation.extension_row_id=$2
              AND operation.extension_id=$3
              AND operation.state='reconciliation_required'
              AND EXISTS (
                    SELECT 1
                      FROM jsonb_array_elements($4::jsonb) grant_row
                      JOIN LATERAL jsonb_array_elements(grant_row -> 'resources')
                        AS resource(value)
                        ON TRUE
                     WHERE grant_row ->> 'capability' = operation.capability
                       AND grant_row ->> 'effect' = operation.effect
                       AND (
                              resource.value = event.effect_envelope -> 'resource'
                           OR (resource.value ->> 'scope' = 'tenant'
                               AND resource.value ->> 'resourceType' =
                                   event.effect_envelope -> 'resource' ->> 'resourceType')
                       )
              )
            ORDER BY operation.updated_at, operation.operation_id
            LIMIT $5"#,
    )
    .bind(context.company_id)
    .bind(extension_row_id)
    .bind(&token.extension_id)
    .bind(SqlxJson(json!(&token.grants)))
    .bind(limit.clamp(1, MAX_RECONCILIATION_RESULTS))
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(operation_from_row)
        .map(|result| {
            let operation = result?;
            validate_envelope_scope(context, token, &operation.envelope)?;
            Ok(operation)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use hsm_api_contract::extension::{
        CapabilityGrant, ExtensionResourceScope, EXTENSION_EFFECT_SCHEMA, EXTENSION_TOKEN_SCHEMA,
    };

    fn token(context: CapabilityTokenContext) -> CapabilityToken {
        let now = Utc::now();
        CapabilityToken {
            schema: EXTENSION_TOKEN_SCHEMA.into(),
            token_id: Uuid::new_v4().to_string(),
            company_id: context.company_id,
            principal_id: context.principal_id,
            task_id: context.task_id,
            run_id: context.run_id,
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            grants: vec![CapabilityGrant {
                capability: "crm.customer.update".into(),
                effect: EffectClass::ExternalMutation,
                resources: vec![ExtensionResourceScope::Exact {
                    resource_type: "crm.customer".into(),
                    resource_id: "customer-1".into(),
                }],
            }],
            audience: "acme.salesforce".into(),
            issued_at: now,
            expires_at: now + Duration::minutes(5),
            generation_epoch: 3,
            delegable: false,
        }
    }

    fn prepared(context: CapabilityTokenContext) -> ExtensionEffect {
        ExtensionEffect {
            schema: EXTENSION_EFFECT_SCHEMA.into(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            company_id: context.company_id,
            task_id: context.task_id,
            run_id: context.run_id,
            invocation_id: Uuid::new_v4(),
            operation_id: Uuid::new_v4(),
            capability: "crm.customer.update".into(),
            effect: EffectClass::ExternalMutation,
            resource: ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "customer-1".into(),
            },
            state: ExtensionEffectState::Prepared,
            idempotency_key: "customer-update-1".into(),
            input_digest: format!("sha256:{}", "a".repeat(64)),
            external_reference: None,
            prepared_effect: json!({"customer_id": "digest-only-in-receipt"}),
            verification: json!({}),
            failure: json!({}),
            occurred_at: Utc::now(),
        }
    }

    #[test]
    fn scope_effect_and_resource_grant_fail_closed() {
        let context = CapabilityTokenContext {
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            run_id: Some(Uuid::new_v4()),
        };
        let mut token = token(context);
        let effect = prepared(context);
        validate_envelope_scope(context, &token, &effect).expect("matching scope");
        token.grants[0].resources[0] = ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "customer-2".into(),
        };
        assert!(validate_envelope_scope(context, &token, &effect).is_err());
    }

    #[test]
    fn receipt_contains_digests_and_not_raw_effect_values() {
        let context = CapabilityTokenContext {
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: Some(Uuid::new_v4()),
        };
        let token = token(context);
        let effect = prepared(context);
        let receipt = receipt_payload(&token, &effect, 1).expect("receipt payload");
        let encoded = serde_json::to_string(&receipt).expect("serialize receipt");
        assert!(receipt["raw_effect_data_excluded"].as_bool().unwrap());
        assert!(!encoded.contains("digest-only-in-receipt"));
        assert_eq!(receipt["state_version"], 1);
    }

    #[test]
    fn prepared_envelope_is_bounded() {
        let context = CapabilityTokenContext {
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: Some(Uuid::new_v4()),
        };
        let mut effect = prepared(context);
        effect.prepared_effect = json!({"payload": "x".repeat(MAX_EFFECT_ENVELOPE_BYTES)});
        assert!(validate_envelope(&effect).is_err());
    }
}
