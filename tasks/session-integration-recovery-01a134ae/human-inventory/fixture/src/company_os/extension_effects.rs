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
use hsm_api_contract::extension_policy::{
    EffectiveExtensionPolicy, EffectivePolicyDecision, ExtensionPolicyAdvice,
    ExtensionPolicyChallenge,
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

impl From<super::extension_policy::ExtensionPolicyProjectionError> for ExtensionEffectError {
    fn from(error: super::extension_policy::ExtensionPolicyProjectionError) -> Self {
        match error {
            super::extension_policy::ExtensionPolicyProjectionError::Db(error) => Self::Db(error),
            super::extension_policy::ExtensionPolicyProjectionError::Refused(reason) => {
                Self::Refused(reason)
            }
            super::extension_policy::ExtensionPolicyProjectionError::ApprovalRequired(required) => {
                Self::Refused(format!(
                    "approval_required for policy challenge {}",
                    required.challenge_id
                ))
            }
            super::extension_policy::ExtensionPolicyProjectionError::Invalid(reason) => {
                Self::Invalid(reason)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEffectOperation {
    pub envelope: ExtensionEffect,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_input_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_advice_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_result_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_policy_decision: Option<String>,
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
    policy_input_digest: Option<String>,
    policy_advice_digest: Option<String>,
    policy_result_digest: Option<String>,
    effective_policy_decision: Option<String>,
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
        policy_input_digest: row.policy_input_digest,
        policy_advice_digest: row.policy_advice_digest,
        policy_result_digest: row.policy_result_digest,
        effective_policy_decision: row.effective_policy_decision,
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
    policy: Option<(&str, &str, &str, Option<&EffectiveExtensionPolicy>)>,
) -> Result<Value, ExtensionEffectError> {
    let envelope = serde_json::to_value(effect)
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))?;
    let mut payload = json!({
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
    });
    if let Some((input_digest, advice_digest, result_digest, effective)) = policy {
        payload["policy_input_digest"] = json!(input_digest);
        payload["policy_advice_digest"] = json!(advice_digest);
        payload["policy_result_digest"] = json!(result_digest);
        payload["policy_decision"] = json!(match effective.map(|policy| policy.decision) {
            Some(EffectivePolicyDecision::RequireHumanApproval) => "require_human_approval",
            Some(EffectivePolicyDecision::Deny) => "deny",
            Some(EffectivePolicyDecision::Allow) | None => "allow",
        });
        if let Some(policy) = effective {
            payload["policy_schema"] = json!(policy.schema);
            payload["policy_contributors"] = json!(policy.contributors);
            payload["policy_reason_codes"] = json!(policy.reason_codes);
        }
    }
    Ok(payload)
}

async fn append_effect_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
    state_version: i64,
    policy: Option<(&str, &str, &str, Option<&EffectiveExtensionPolicy>)>,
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
    .bind(receipt_payload(token, effect, state_version, policy)?)
    .fetch_one(&mut **tx)
    .await?;
    Ok(receipt_id)
}

async fn append_policy_refusal_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
    policy: &EffectiveExtensionPolicy,
) -> Result<Uuid, ExtensionEffectError> {
    let payload = json!({
        "schema": "hsm.company_os.extension_effect_policy_refusal.v1",
        "token_id": token.token_id,
        "operation_id": effect.operation_id,
        "extension_id": effect.extension_id,
        "extension_version": effect.extension_version,
        "invocation_id": effect.invocation_id,
        "capability": effect.capability,
        "effect": effect_name(effect.effect),
        "resource_scope_digest": canonical_input_digest(&json!(&effect.resource)),
        "input_digest": effect.input_digest,
        "policy_schema": policy.schema,
        "policy_decision": match policy.decision {
            EffectivePolicyDecision::Allow => "allow",
            EffectivePolicyDecision::RequireHumanApproval => "require_human_approval",
            EffectivePolicyDecision::Deny => "deny",
        },
        "policy_input_digest": policy.input_digest,
        "policy_advice_digest": policy.advice_digest,
        "policy_result_digest": policy_result_digest(policy)?,
        "policy_contributors": policy.contributors,
        "policy_reason_codes": policy.reason_codes,
        "raw_effect_data_excluded": true,
    });
    Ok(sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id,actor,origin,action,subject_type,subject_id,payload)
           VALUES ($1,'extension_host','system','authored_extension_effect_policy_refused',
                   'company_extension_effect',$2,$3)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(effect.operation_id.to_string())
    .bind(payload)
    .fetch_one(&mut **tx)
    .await?)
}

fn policy_result_digest(policy: &EffectiveExtensionPolicy) -> Result<String, ExtensionEffectError> {
    serde_json::to_value(policy)
        .map(|value| canonical_input_digest(&value))
        .map_err(|error| ExtensionEffectError::Invalid(error.to_string()))
}

async fn load_operation_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    extension_row_id: Uuid,
    operation_id: Uuid,
) -> Result<Option<ExtensionEffectOperation>, ExtensionEffectError> {
    let row = sqlx::query_as::<_, ExtensionEffectDbRow>(
        r#"SELECT event.effect_envelope, operation.policy_input_digest,
                  operation.policy_advice_digest, operation.policy_result_digest,
                  operation.effective_policy_decision,
                  operation.state_version,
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
    executor_pool: &PgPool,
    runtime_pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    advice: &[ExtensionPolicyAdvice],
    effect: ExtensionEffect,
) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
    let challenge = preview_effect_policy(
        executor_pool,
        context,
        extension_row_id,
        token,
        effect.clone(),
    )
    .await?;
    super::extension_policy::bind_effect_policy_advice(
        executor_pool,
        context,
        extension_row_id,
        token,
        challenge.challenge_id,
        advice,
    )
    .await?;
    let authorization = match super::extension_policy::authorize_effect_policy(
        executor_pool,
        context,
        extension_row_id,
        token,
        challenge.challenge_id,
        advice,
        None,
    )
    .await
    {
        Ok(authorization) => authorization,
        Err(error) => {
            let mut executor_tx = company_os_core::database::begin_tenant_transaction(
                executor_pool,
                context.company_id,
            )
            .await?;
            let policy = super::extension_policy::compose_effect_policy_tx(
                &mut executor_tx,
                context,
                extension_row_id,
                &effect,
                advice,
            )
            .await?;
            executor_tx.rollback().await?;
            let mut runtime_tx = company_os_core::database::begin_tenant_transaction(
                runtime_pool,
                context.company_id,
            )
            .await?;
            append_policy_refusal_receipt(
                &mut runtime_tx,
                context.company_id,
                token,
                &effect,
                &policy,
            )
            .await?;
            runtime_tx.commit().await?;
            return Err(error.into());
        }
    };
    prepare_effect_operation_with_authorization(
        runtime_pool,
        context,
        extension_row_id,
        token,
        authorization.authorization_id,
        effect,
    )
    .await
}

pub async fn preview_effect_policy(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    mut effect: ExtensionEffect,
) -> Result<ExtensionPolicyChallenge, ExtensionEffectError> {
    effect.input_digest.make_ascii_lowercase();
    if effect.state != ExtensionEffectState::Prepared {
        return Err(ExtensionEffectError::Invalid(
            "a policy challenge requires a prepared effect envelope".into(),
        ));
    }
    authorize_effect(pool, context, extension_row_id, token, &effect).await?;
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, context.company_id).await?;
    authorize_effect_tx(&mut tx, context, extension_row_id, token, &effect).await?;
    let (challenge, _) = super::extension_policy::create_effect_policy_challenge_tx(
        &mut tx,
        context,
        extension_row_id,
        token,
        &effect,
    )
    .await?;
    tx.commit().await?;
    Ok(challenge)
}

pub async fn prepare_effect_operation_with_challenge(
    executor_pool: &PgPool,
    runtime_pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    requested_challenge_id: Option<Uuid>,
    advice: &[ExtensionPolicyAdvice],
    effect: ExtensionEffect,
) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
    let challenge_id = requested_challenge_id.ok_or_else(|| {
        ExtensionEffectError::Invalid(
            "effect prepare requires an executor-issued policy challenge".into(),
        )
    })?;
    super::extension_policy::bind_effect_policy_advice(
        executor_pool,
        context,
        extension_row_id,
        token,
        challenge_id,
        advice,
    )
    .await?;
    let authorization = super::extension_policy::authorize_effect_policy(
        executor_pool,
        context,
        extension_row_id,
        token,
        challenge_id,
        advice,
        None,
    )
    .await?;
    prepare_effect_operation_with_authorization(
        runtime_pool,
        context,
        extension_row_id,
        token,
        authorization.authorization_id,
        effect,
    )
    .await
}

pub async fn prepare_effect_operation_with_authorization(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    authorization_id: Uuid,
    mut effect: ExtensionEffect,
) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
    effect.input_digest.make_ascii_lowercase();
    if effect.state != ExtensionEffectState::Prepared {
        return Err(ExtensionEffectError::Invalid(
            "a new effect operation must begin in prepared state".into(),
        ));
    }
    authorize_effect(pool, context, extension_row_id, token, &effect).await?;

    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, context.company_id).await?;
    authorize_effect_tx(&mut tx, context, extension_row_id, token, &effect).await?;
    let lock_key = format!(
        "{}\u{1f}{}\u{1f}{}",
        context.company_id, effect.extension_id, effect.idempotency_key
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(lock_key)
        .execute(&mut *tx)
        .await?;
    let existing_id: Option<Uuid> = sqlx::query_scalar(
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
    if let Some(existing_id) = existing_id {
        let existing =
            load_operation_tx(&mut tx, context.company_id, extension_row_id, existing_id)
                .await?
                .ok_or_else(|| {
                    ExtensionEffectError::Invalid(
                        "effect operation exists without its current event projection".into(),
                    )
                })?;
        let initial: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT effect_envelope
                 FROM company_extension_effect_events
                WHERE company_id=$1 AND operation_id=$2 AND sequence=1"#,
        )
        .bind(context.company_id)
        .bind(existing_id)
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
        let bound_authorization: Option<Uuid> = sqlx::query_scalar(
            "SELECT policy_authorization_id FROM company_extension_effect_operations WHERE company_id=$1 AND operation_id=$2",
        )
        .bind(context.company_id)
        .bind(existing_id)
        .fetch_one(&mut *tx)
        .await?;
        if bound_authorization != Some(authorization_id) {
            return Err(ExtensionEffectError::Conflict(
                "idempotency key is already bound to a different final policy authorization".into(),
            ));
        }
        tx.commit().await?;
        return Ok(existing);
    }
    let row = sqlx::query(
        r#"SELECT challenge_id,policy_input_digest,policy_advice_digest,
                  policy_result_digest,policy_result
             FROM company_extension_effect_policy_authorizations
            WHERE company_id=$1 AND authorization_id=$2
              AND authority_token_id=$3::uuid AND extension_row_id=$4
              AND principal_id=$5 AND operation_id=$6
              AND consumed_at IS NULL AND invalidated_at IS NULL
              AND expires_at>clock_timestamp()
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(authorization_id)
    .bind(&token.token_id)
    .bind(extension_row_id)
    .bind(context.principal_id)
    .bind(effect.operation_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ExtensionEffectError::Refused(
            "final policy authorization is missing, expired, consumed, or mismatched".into(),
        )
    })?;
    use sqlx::Row;
    let policy_input_digest = row.get::<String, _>("policy_input_digest");
    let policy_advice_digest = row.get::<String, _>("policy_advice_digest");
    let policy_result_digest = row.get::<String, _>("policy_result_digest");
    let policy = serde_json::from_value::<EffectiveExtensionPolicy>(
        row.get::<SqlxJson<Value>, _>("policy_result").0,
    )
    .map_err(|error| {
        ExtensionEffectError::Invalid(format!("stored final policy result is invalid: {error}"))
    })?;
    let receipt_id = append_effect_receipt(
        &mut tx,
        context.company_id,
        token,
        &effect,
        1,
        Some((
            &policy_input_digest,
            &policy_advice_digest,
            &policy_result_digest,
            Some(&policy),
        )),
    )
    .await?;
    let authority_token_id = Uuid::parse_str(&token.token_id).map_err(|error| {
        ExtensionEffectError::Invalid(format!("capability token id is not a UUID: {error}"))
    })?;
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
        r#"SELECT prepared_at,committed_at,terminal_at,updated_at
              FROM company_prepare_extension_effect($1,$2)"#,
    )
    .bind(SqlxJson(json!({
        "operationId": effect.operation_id,
        "companyId": context.company_id,
        "extensionRowId": extension_row_id,
        "extensionId": effect.extension_id,
        "extensionVersion": effect.extension_version,
        "principalId": context.principal_id,
        "taskId": context.task_id,
        "runId": context.run_id,
        "invocationId": effect.invocation_id,
        "capability": effect.capability,
        "effect": effect_name(effect.effect),
        "resource": effect.resource,
        "idempotencyKey": effect.idempotency_key,
        "inputDigest": effect.input_digest,
        "policyAuthorizationId": authorization_id,
        "authorityTokenId": authority_token_id,
        "preparedEffect": effect.prepared_effect,
        "receiptId": receipt_id,
        "occurredAt": effect.occurred_at,
    })))
    .bind(SqlxJson(effect_json.clone()))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ExtensionEffectOperation {
        envelope: effect,
        policy_input_digest: Some(policy_input_digest),
        policy_advice_digest: Some(policy_advice_digest),
        policy_result_digest: Some(policy_result_digest),
        effective_policy_decision: Some("allow".into()),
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
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, context.company_id).await?;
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
    let receipt_id = append_effect_receipt(
        &mut tx,
        context.company_id,
        token,
        &effect,
        next_version,
        match (
            current.policy_input_digest.as_deref(),
            current.policy_advice_digest.as_deref(),
            current.policy_result_digest.as_deref(),
            current.effective_policy_decision.as_deref(),
        ) {
            (Some(input), Some(advice), Some(result), Some("allow")) => {
                Some((input, advice, result, None))
            }
            (None, None, None, None)
                if matches!(
                    effect.state,
                    ExtensionEffectState::ReconciliationRequired | ExtensionEffectState::Failed
                ) =>
            {
                None
            }
            (None, None, None, None) => {
                return Err(ExtensionEffectError::Refused(
                    "legacy unbound effect may only reconcile or fail".into(),
                ));
            }
            _ => {
                return Err(ExtensionEffectError::Invalid(
                    "stored effect operation has partial policy identity".into(),
                ));
            }
        },
    )
    .await?;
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
        r#"SELECT prepared_at,committed_at,terminal_at,updated_at
              FROM company_transition_extension_effect($1,$2)"#,
    )
    .bind(SqlxJson(json!({
        "companyId": context.company_id,
        "extensionRowId": extension_row_id,
        "operationId": effect.operation_id,
        "expectedStateVersion": expected_state_version,
        "nextStateVersion": next_version,
        "state": state,
        "externalReference": effect.external_reference,
        "verification": effect.verification,
        "failure": effect.failure,
        "receiptId": receipt_id,
        "occurredAt": effect.occurred_at,
    })))
    .bind(SqlxJson(effect_json))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ExtensionEffectOperation {
        envelope: effect,
        policy_input_digest: current.policy_input_digest,
        policy_advice_digest: current.policy_advice_digest,
        policy_result_digest: current.policy_result_digest,
        effective_policy_decision: current.effective_policy_decision,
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
        r#"SELECT event.effect_envelope, operation.policy_input_digest,
                  operation.policy_advice_digest, operation.policy_result_digest,
                  operation.effective_policy_decision,
                  operation.state_version,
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
        r#"SELECT event.effect_envelope, operation.policy_input_digest,
                  operation.policy_advice_digest, operation.policy_result_digest,
                  operation.effective_policy_decision,
                  operation.state_version,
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
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    use openssl::{
        ec::{EcGroup, EcKey},
        nid::Nid,
        pkey::PKey,
    };

    use super::*;
    use crate::company_os::extension_trust::{
        canonical_manifest_hash, grant_capabilities, mint_capability_token, register_extension,
        transition_extension,
    };
    use chrono::Duration;
    use hsm_api_contract::extension::{
        CapabilityGrant, ExtensionResourceScope, EXTENSION_EFFECT_SCHEMA, EXTENSION_TOKEN_SCHEMA,
    };

    async fn migrate_reviewed_snapshot(pool: &PgPool) {
        // A reviewed-snapshot lane can point these tests at a committed migration
        // tree via `HSM_COMMITTED_MIGRATIONS_DIR`. Unset, the crate's own
        // `migrations/` is the reviewed set, so the suite runs unattended like
        // every other `#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]` case here.
        let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
            .unwrap_or_else(|_| format!("{}/migrations", env!("CARGO_MANIFEST_DIR")));
        sqlx::migrate::Migrator::new(std::path::Path::new(&migrations))
            .await
            .unwrap()
            .run(pool)
            .await
            .unwrap();
    }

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
        let receipt = receipt_payload(&token, &effect, 1, None).expect("receipt payload");
        let encoded = serde_json::to_string(&receipt).expect("serialize receipt");
        assert!(receipt["raw_effect_data_excluded"].as_bool().unwrap());
        assert!(!encoded.contains("digest-only-in-receipt"));
        assert_eq!(receipt["state_version"], 1);
    }

    #[test]
    fn prepared_receipt_binds_effective_policy_digests() {
        use hsm_api_contract::extension_policy::{
            EffectiveExtensionPolicy, EffectivePolicyDecision, HumanPolicyDecision,
            EXTENSION_POLICY_RESULT_SCHEMA,
        };

        let context = CapabilityTokenContext {
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: Some(Uuid::new_v4()),
        };
        let policy = EffectiveExtensionPolicy {
            schema: EXTENSION_POLICY_RESULT_SCHEMA.into(),
            decision: EffectivePolicyDecision::Allow,
            human_decision: HumanPolicyDecision::NotRequired,
            input_digest: format!("sha256:{}", "b".repeat(64)),
            advice_digest: format!("sha256:{}", "c".repeat(64)),
            contributors: Vec::new(),
            reason_codes: Vec::new(),
        };
        let result_digest = policy_result_digest(&policy).unwrap();
        let receipt = receipt_payload(
            &token(context),
            &prepared(context),
            1,
            Some((
                &policy.input_digest,
                &policy.advice_digest,
                &result_digest,
                Some(&policy),
            )),
        )
        .expect("receipt payload");
        assert_eq!(receipt["policy_input_digest"], policy.input_digest);
        assert_eq!(receipt["policy_advice_digest"], policy.advice_digest);
        assert_eq!(receipt["policy_result_digest"], result_digest);
        assert_eq!(receipt["policy_decision"], "allow");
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

    fn universal_manifest(human_approval: &str, effect: EffectClass) -> Value {
        json!({
            "apiVersion": "hsm.extension.manifest.v1",
            "kind": "Extension",
            "metadata": {
                "id": "acme.salesforce",
                "version": "2.1.0",
                "publisher": "acme",
                "digest": format!("sha256:{}", "a".repeat(64))
            },
            "spec": {
                "type": "connector",
                "protocol": "https",
                "entrypoint": "https://connector.example.test/hsm",
                "capabilities": [{
                    "id": "crm.customer.update",
                    "effect": effect,
                    "idempotencyRequired": true,
                    "verificationRequired": true
                }],
                "permissions": {},
                "governance": {
                    "humanApproval": human_approval,
                    "idempotency": "required",
                    "verification": "required",
                    "receipts": true
                }
            }
        })
    }

    async fn trusted_effect_authority_for_effect(
        pool: &PgPool,
        human_approval: &str,
        task: Option<(&str, bool)>,
        effect: EffectClass,
    ) -> (Uuid, CapabilityTokenContext, CapabilityToken) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("extension-effect-policy-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();
        let manifest = universal_manifest(human_approval, effect);
        let hash = canonical_manifest_hash(&manifest);
        let staged = register_extension(pool, company_id, &manifest, &hash, false, &[])
            .await
            .unwrap();
        grant_capabilities(pool, company_id, staged.id, &["crm.customer.update"])
            .await
            .unwrap();
        transition_extension(pool, company_id, staged.id, "reviewed", None)
            .await
            .unwrap();
        transition_extension(pool, company_id, staged.id, "trusted", Some("operator"))
            .await
            .unwrap();
        let task_id = if let Some((state, requires_human)) = task {
            Some(
                sqlx::query_scalar(
                    r#"INSERT INTO tasks(
                           company_id,title,state,requires_human,display_number,
                           goal_ancestry,step_policy
                       ) VALUES ($1,$2,$3,$4,1,'[]'::jsonb,'{}'::jsonb)
                       RETURNING id"#,
                )
                .bind(company_id)
                .bind(format!("extension effect policy task {}", Uuid::new_v4()))
                .bind(state)
                .bind(requires_human)
                .fetch_one(pool)
                .await
                .unwrap(),
            )
        } else {
            None
        };
        let context = CapabilityTokenContext {
            company_id,
            principal_id: Uuid::new_v4(),
            task_id,
            run_id: None,
        };
        let token = mint_capability_token(
            pool,
            staged.id,
            context,
            &[CapabilityGrant {
                capability: "crm.customer.update".into(),
                effect,
                resources: vec![ExtensionResourceScope::Exact {
                    resource_type: "crm.customer".into(),
                    resource_id: "customer-1".into(),
                }],
            }],
            Duration::minutes(5),
        )
        .await
        .unwrap();
        super::super::extension_policy::record_tenant_effect_policy(
            pool,
            company_id,
            "crm.customer.update",
            effect,
            hsm_api_contract::extension_policy::AuthoritativePolicyDecision::Allow,
            None,
            "operator",
            "test tenant policy",
        )
        .await
        .unwrap();
        (staged.id, context, token)
    }

    async fn trusted_effect_authority_with_task(
        pool: &PgPool,
        human_approval: &str,
        task: Option<(&str, bool)>,
    ) -> (Uuid, CapabilityTokenContext, CapabilityToken) {
        trusted_effect_authority_for_effect(
            pool,
            human_approval,
            task,
            EffectClass::ExternalMutation,
        )
        .await
    }

    async fn trusted_effect_authority(
        pool: &PgPool,
        human_approval: &str,
    ) -> (Uuid, CapabilityTokenContext, CapabilityToken) {
        trusted_effect_authority_with_task(pool, human_approval, None).await
    }

    async fn current_policy_input_digest(
        pool: &PgPool,
        context: CapabilityTokenContext,
        extension_row_id: Uuid,
        effect: &ExtensionEffect,
    ) -> String {
        let mut tx = pool.begin().await.unwrap();
        let policy = super::super::extension_policy::compose_effect_policy_input_tx(
            &mut tx,
            context,
            extension_row_id,
            effect,
        )
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        policy.input.canonical_digest().unwrap()
    }

    fn policy_advice(
        input_digest: String,
        policy_extension_id: &str,
        decision: hsm_api_contract::extension_policy::ExtensionPolicyAdviceDecision,
        reason_codes: &[&str],
    ) -> ExtensionPolicyAdvice {
        ExtensionPolicyAdvice {
            schema: hsm_api_contract::extension_policy::EXTENSION_POLICY_ADVICE_SCHEMA.into(),
            policy_extension_id: policy_extension_id.into(),
            policy_extension_version: "2.1.0".into(),
            input_digest,
            decision,
            reason_codes: reason_codes.iter().map(|reason| (*reason).into()).collect(),
        }
    }

    async fn seed_externally_verified_effect_approval(
        pool: &PgPool,
        context: CapabilityTokenContext,
        effect: &ExtensionEffect,
        challenge: &ExtensionPolicyChallenge,
        advice_digest: &str,
    ) -> Uuid {
        let principal = format!("test-human-{}", Uuid::new_v4());
        let credential_id = format!("test-credential-{}", Uuid::new_v4());
        let user_unique_id = Uuid::new_v4();

        // Use the production ES256 registry entry point, including DER/curve
        // validation and key-id derivation. This fixture owns no authenticator
        // private key after the public key has been registered.
        let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
        let ec_key = EcKey::generate(&group).unwrap();
        let public_key = PKey::from_ec_key(ec_key).unwrap();
        let public_key_der_base64 = BASE64.encode(public_key.public_key_to_der().unwrap());
        let mut connection = pool.acquire().await.unwrap();
        let (signing_key_id, key_id) =
            super::super::event_signatures::register_webauthn_signing_key_tx(
                &mut *connection,
                context.company_id,
                &principal,
                "human",
                None,
                &public_key_der_base64,
                &principal,
                None,
                None,
            )
            .await
            .unwrap();
        drop(connection);

        // company_webauthn_credentials_guard requires these four serialized
        // projection fields to exactly equal the relational columns.
        let passkey = json!({
            "cred": {
                "cred_id": credential_id.clone(),
                "counter": 0,
                "backup_eligible": false,
                "backup_state": false
            }
        });
        sqlx::query(
            r#"INSERT INTO company_webauthn_credentials(
               company_id,signing_key_id,principal,user_unique_id,
               credential_id,passkey,counter,backup_eligible,backup_state
           ) VALUES($1,$2,$3,$4,$5,$6,0,false,false)"#,
        )
        .bind(context.company_id)
        .bind(signing_key_id)
        .bind(&principal)
        .bind(user_unique_id)
        .bind(&credential_id)
        .bind(SqlxJson(passkey))
        .execute(pool)
        .await
        .unwrap();

        let signing_payload = super::super::webauthn_api::extension_effect_approval_signing_payload(
            challenge.challenge_id,
            effect.operation_id,
            context.principal_id,
            &challenge.input_digest,
            advice_digest,
            "approved",
        );
        let payload_digest = super::super::event_signatures::payload_digest(&signing_payload);
        let ceremony_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_webauthn_ceremonies(
               company_id,principal,user_unique_id,kind,payload_digest,
               challenge,state,rp_id,origin,expires_at,created_by,consumed_at
           ) VALUES(
               $1,$2,$3,'authentication',$4,$5,'{}'::jsonb,
               'localhost','http://localhost',clock_timestamp()+interval '5 minutes',
               $2,clock_timestamp()
           ) RETURNING id"#,
        )
        .bind(context.company_id)
        .bind(&principal)
        .bind(user_unique_id)
        .bind(&payload_digest)
        .bind(format!("test-challenge-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap();

        sqlx::query_scalar(
            r#"INSERT INTO company_extension_effect_human_approvals(
               company_id,challenge_id,operation_id,effect_principal_id,
               policy_input_digest,policy_advice_digest,principal,decision,
               webauthn_key_id,webauthn_credential_id,webauthn_counter,
               webauthn_ceremony_id,webauthn_payload_digest,webauthn_response
           ) VALUES(
               $1,$2,$3,$4,$5,$6,$7,'approved',$8,$9,0,$10,$11,'{}'::jsonb
           ) RETURNING approval_id"#,
        )
        .bind(context.company_id)
        .bind(challenge.challenge_id)
        .bind(effect.operation_id)
        .bind(context.principal_id)
        .bind(&challenge.input_digest)
        .bind(advice_digest)
        .bind(&principal)
        .bind(&key_id)
        .bind(&credential_id)
        .bind(ceremony_id)
        .bind(payload_digest)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn prepare_approved_effect(
        pool: &PgPool,
        context: CapabilityTokenContext,
        extension_row_id: Uuid,
        token: &CapabilityToken,
        advice: &[ExtensionPolicyAdvice],
        effect: ExtensionEffect,
    ) -> Result<ExtensionEffectOperation, ExtensionEffectError> {
        // These are the real challenge and advice-binding paths. The challenge
        // snapshots the core, tenant, manifest, task, token and effect identity.
        let challenge =
            preview_effect_policy(pool, context, extension_row_id, token, effect.clone()).await?;
        let advice_digest = super::super::extension_policy::bind_effect_policy_advice(
            pool,
            context,
            extension_row_id,
            token,
            challenge.challenge_id,
            advice,
        )
        .await?;
        let approval_id = seed_externally_verified_effect_approval(
            pool,
            context,
            &effect,
            &challenge,
            &advice_digest,
        )
        .await;

        // Real authorization recomposes policy and invokes the database-owned
        // issuer; it must observe the exact approved evidence seeded above.
        let authorization = super::super::extension_policy::authorize_effect_policy(
            pool,
            context,
            extension_row_id,
            token,
            challenge.challenge_id,
            advice,
            None,
        )
        .await?;
        assert_eq!(authorization.human_approval_id, Some(approval_id));

        // Real prepare revalidates authority, policy identity, task state, core
        // decision and the live WebAuthn evidence chain before consuming it.
        prepare_effect_operation_with_authorization(
            pool,
            context,
            extension_row_id,
            token,
            authorization.authorization_id,
            effect,
        )
        .await
    }

    #[sqlx::test(migrations = false)]
    async fn required_approval_refuses_before_effect_rows_and_records_policy_evidence(
        pool: PgPool,
    ) {
        migrate_reviewed_snapshot(&pool).await;
        let (extension_row_id, context, token) = trusted_effect_authority(&pool, "always").await;
        let effect = prepared(context);
        let operation_id = effect.operation_id;

        let error =
            prepare_effect_operation(&pool, &pool, context, extension_row_id, &token, &[], effect)
                .await
                .expect_err("unbound required approval must refuse prepare");
        assert!(matches!(error, ExtensionEffectError::Refused(_)));

        let operation_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1",
        )
        .bind(context.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_extension_effect_events WHERE company_id=$1",
        )
        .bind(context.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((operation_count, event_count), (0, 0));

        let receipt: Value = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='authored_extension_effect_policy_refused' AND subject_id=$2",
        )
        .bind(context.company_id)
        .bind(operation_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("policy refusal receipt");
        assert_eq!(receipt["policy_decision"], "require_human_approval");
        assert!(receipt["policy_input_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert!(receipt["policy_advice_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert_eq!(receipt["raw_effect_data_excluded"], true);
    }

    async fn assert_sensitive_core_refusal(pool: PgPool, effect_class: EffectClass) {
        migrate_reviewed_snapshot(&pool).await;
        let (extension_row_id, context, token) =
            trusted_effect_authority_for_effect(&pool, "policy_controlled", None, effect_class)
                .await;
        let mut effect = prepared(context);
        effect.effect = effect_class;
        let operation_id = effect.operation_id;
        let error =
            prepare_effect_operation(&pool, &pool, context, extension_row_id, &token, &[], effect)
                .await
                .expect_err("tenant allow cannot authorize a sensitive effect without a human");
        assert!(
            matches!(error, ExtensionEffectError::Refused(_)),
            "{error:?}"
        );
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1), (SELECT count(*) FROM company_extension_effect_events WHERE company_id=$1)",
        )
        .bind(context.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            counts,
            (0, 0),
            "refusal must precede durable effect mutation"
        );
        let receipt: Value = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='authored_extension_effect_policy_refused' AND subject_id=$2",
        )
        .bind(context.company_id)
        .bind(operation_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("sensitive core policy refusal receipt");
        assert_eq!(receipt["policy_decision"], "require_human_approval");
        assert_eq!(receipt["policy_contributors"], json!(["core"]));
    }

    #[sqlx::test(migrations = false)]
    async fn external_write_requires_human_even_when_tenant_and_manifest_allow(pool: PgPool) {
        assert_sensitive_core_refusal(pool, EffectClass::ExternalMutation).await;
    }

    #[sqlx::test(migrations = false)]
    async fn communication_requires_human_even_when_tenant_and_manifest_allow(pool: PgPool) {
        assert_sensitive_core_refusal(pool, EffectClass::CommunicationEffect).await;
    }

    #[sqlx::test(migrations = false)]
    async fn allowed_prepare_persists_policy_digests_in_receipt(pool: PgPool) {
        migrate_reviewed_snapshot(&pool).await;
        let (extension_row_id, context, token) =
            trusted_effect_authority(&pool, "policy_controlled").await;
        let operation = prepare_approved_effect(
            &pool,
            context,
            extension_row_id,
            &token,
            &[],
            prepared(context),
        )
        .await
        .expect("exact approved authoritative policy allows prepare");
        let receipt: Value = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND id=$2",
        )
        .bind(context.company_id)
        .bind(operation.latest_receipt_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipt["policy_decision"], "allow");
        assert!(receipt["policy_input_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert!(receipt["policy_advice_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
    }

    #[sqlx::test(migrations = false)]
    async fn idempotent_replay_refuses_changed_policy_identity(pool: PgPool) {
        use hsm_api_contract::extension_policy::ExtensionPolicyAdviceDecision;

        migrate_reviewed_snapshot(&pool).await;

        let (extension_row_id, context, token) =
            trusted_effect_authority(&pool, "policy_controlled").await;
        let effect = prepared(context);
        let policy_input_digest =
            current_policy_input_digest(&pool, context, extension_row_id, &effect).await;
        prepare_approved_effect(
            &pool,
            context,
            extension_row_id,
            &token,
            &[],
            effect.clone(),
        )
        .await
        .expect("initial policy identity prepares");

        let changed_advice = [policy_advice(
            policy_input_digest,
            "acme.salesforce",
            ExtensionPolicyAdviceDecision::Abstain,
            &[],
        )];
        let error = prepare_approved_effect(
            &pool,
            context,
            extension_row_id,
            &token,
            &changed_advice,
            effect,
        )
        .await
        .expect_err("an idempotency key must bind the exact policy identity");
        assert!(matches!(error, ExtensionEffectError::Conflict(_)));
    }

    #[sqlx::test(migrations = false)]
    async fn restrictive_policy_advice_refuses_before_effect_mutation(pool: PgPool) {
        use hsm_api_contract::extension_policy::ExtensionPolicyAdviceDecision;

        migrate_reviewed_snapshot(&pool).await;

        let (extension_row_id, context, token) =
            trusted_effect_authority(&pool, "policy_controlled").await;
        let effect = prepared(context);
        let operation_id = effect.operation_id;
        let advice = [policy_advice(
            current_policy_input_digest(&pool, context, extension_row_id, &effect).await,
            "acme.salesforce",
            ExtensionPolicyAdviceDecision::Deny,
            &["blocked_customer"],
        )];

        let error = prepare_effect_operation(
            &pool,
            &pool,
            context,
            extension_row_id,
            &token,
            &advice,
            effect,
        )
        .await
        .expect_err("restrictive advice must refuse preparation");
        assert!(matches!(error, ExtensionEffectError::Refused(_)));
        let counts: (i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1),
                   (SELECT count(*) FROM company_extension_effect_events WHERE company_id=$1)"#,
        )
        .bind(context.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(counts, (0, 0));
        let decision: String = sqlx::query_scalar(
            r#"SELECT payload ->> 'policy_decision'
                 FROM governance_events
                WHERE company_id=$1
                  AND action='authored_extension_effect_policy_refused'
                  AND subject_id=$2"#,
        )
        .bind(context.company_id)
        .bind(operation_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(decision, "deny");
    }

    #[sqlx::test(migrations = false)]
    async fn terminal_task_state_is_an_authoritative_denial(pool: PgPool) {
        migrate_reviewed_snapshot(&pool).await;
        let (extension_row_id, context, token) = trusted_effect_authority_with_task(
            &pool,
            "policy_controlled",
            Some(("cancelled", false)),
        )
        .await;

        let effect = prepared(context);
        let operation_id = effect.operation_id;
        let error =
            prepare_effect_operation(&pool, &pool, context, extension_row_id, &token, &[], effect)
                .await
                .expect_err("terminal task authority must deny a new effect");
        assert!(
            matches!(error, ExtensionEffectError::Refused(_)),
            "terminal task must be refused, got: {error:?}"
        );
        let operation_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1",
        )
        .bind(context.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(operation_count, 0);
        let receipt: Value = sqlx::query_scalar(
            r#"SELECT payload
                 FROM governance_events
                WHERE company_id=$1
                  AND action='authored_extension_effect_policy_refused'
                  AND subject_id=$2"#,
        )
        .bind(context.company_id)
        .bind(operation_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("terminal task policy refusal receipt");
        assert_eq!(receipt["policy_decision"], "deny");
        assert!(receipt["policy_contributors"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some("task"))));
    }

    #[sqlx::test(migrations = false)]
    async fn concurrent_task_gate_change_cannot_race_past_prepare(pool: PgPool) {
        migrate_reviewed_snapshot(&pool).await;
        let (extension_row_id, context, token) =
            trusted_effect_authority_with_task(&pool, "policy_controlled", Some(("open", false)))
                .await;
        let task_id = context.task_id.unwrap();
        let mut gate_tx = pool.begin().await.unwrap();
        sqlx::query("UPDATE tasks SET requires_human=true WHERE company_id=$1 AND id=$2")
            .bind(context.company_id)
            .bind(task_id)
            .execute(&mut *gate_tx)
            .await
            .unwrap();

        let prepare_pool = pool.clone();
        let mut prepare = tokio::spawn(async move {
            prepare_effect_operation(
                &prepare_pool,
                &prepare_pool,
                context,
                extension_row_id,
                &token,
                &[],
                prepared(context),
            )
            .await
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), &mut prepare)
                .await
                .is_err(),
            "prepare crossed an uncommitted authoritative task-gate change"
        );
        gate_tx.commit().await.unwrap();
        let error = tokio::time::timeout(std::time::Duration::from_secs(5), prepare)
            .await
            .expect("prepare resumed after task gate commit")
            .expect("prepare task joined")
            .expect_err("committed task gate must refuse preparation");
        assert!(matches!(error, ExtensionEffectError::Refused(_)));
    }

    #[sqlx::test(migrations = false)]
    async fn duplicate_policy_advisers_fail_before_durable_mutation(pool: PgPool) {
        use hsm_api_contract::extension_policy::ExtensionPolicyAdviceDecision;

        migrate_reviewed_snapshot(&pool).await;

        let (extension_row_id, context, token) =
            trusted_effect_authority(&pool, "policy_controlled").await;
        let effect = prepared(context);
        let input_digest =
            current_policy_input_digest(&pool, context, extension_row_id, &effect).await;
        let duplicate = policy_advice(
            input_digest,
            "acme.salesforce",
            ExtensionPolicyAdviceDecision::Abstain,
            &[],
        );

        let error = prepare_effect_operation(
            &pool,
            &pool,
            context,
            extension_row_id,
            &token,
            &[duplicate.clone(), duplicate],
            effect,
        )
        .await
        .expect_err("duplicate adviser identities must fail closed");
        assert!(matches!(error, ExtensionEffectError::Invalid(_)));
        let counts: (i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT count(*) FROM company_extension_effect_operations WHERE company_id=$1),
                   (SELECT count(*) FROM company_extension_effect_events WHERE company_id=$1),
                   (SELECT count(*) FROM governance_events
                     WHERE company_id=$1 AND action='authored_extension_effect_policy_refused')"#,
        )
        .bind(context.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(counts, (0, 0, 0));
    }
}
