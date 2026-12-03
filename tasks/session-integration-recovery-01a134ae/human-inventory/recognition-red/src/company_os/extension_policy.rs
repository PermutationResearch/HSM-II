//! Host-owned projection of extension policy at the final effect boundary.

use chrono::{Duration, Utc};
use hsm_api_contract::extension::{
    canonical_input_digest, ApprovalMode, CapabilityToken, EffectClass, ExtensionEffect,
    ExtensionManifest,
};
use hsm_api_contract::extension_policy::{
    authoritative_approval_required, canonical_policy_advice, compose_extension_policy,
    AuthoritativePolicyDecision, EffectiveExtensionPolicy, EffectivePolicyDecision,
    ExtensionPolicyAdvice, ExtensionPolicyApprovalRequired, ExtensionPolicyAuthorization,
    ExtensionPolicyChallenge, ExtensionPolicyError, ExtensionPolicyInput, HumanPolicyDecision,
    EXTENSION_POLICY_AUTHORIZATION_SCHEMA, EXTENSION_POLICY_CHALLENGE_SCHEMA,
    EXTENSION_POLICY_INPUT_SCHEMA,
};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;
use webauthn_rs::prelude::PublicKeyCredential;

use super::extension_trust::CapabilityTokenContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthoritativeEffectDecisions {
    pub extension_requirement: AuthoritativePolicyDecision,
    pub task_decision: AuthoritativePolicyDecision,
    pub human_decision: HumanPolicyDecision,
}

#[derive(Clone, Debug)]
pub struct ComposedEffectPolicyInput {
    pub input: ExtensionPolicyInput,
    pub human_decision: HumanPolicyDecision,
    pub task_authority_state: Option<String>,
    pub task_authority_requires_human: Option<bool>,
    pub task_authority_updated_at: Option<chrono::DateTime<Utc>>,
}

#[derive(Debug)]
pub enum ExtensionPolicyProjectionError {
    Db(sqlx::Error),
    Refused(String),
    ApprovalRequired(ExtensionPolicyApprovalRequired),
    Invalid(String),
}

impl std::fmt::Display for ExtensionPolicyProjectionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(formatter, "extension policy database error: {error}"),
            Self::Refused(reason) => write!(formatter, "extension policy refused: {reason}"),
            Self::ApprovalRequired(required) => write!(
                formatter,
                "extension policy approval required for challenge {}",
                required.challenge_id
            ),
            Self::Invalid(reason) => write!(formatter, "extension policy invalid: {reason}"),
        }
    }
}

impl std::error::Error for ExtensionPolicyProjectionError {}

impl From<sqlx::Error> for ExtensionPolicyProjectionError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

impl From<ExtensionPolicyError> for ExtensionPolicyProjectionError {
    fn from(error: ExtensionPolicyError) -> Self {
        Self::Invalid(error.to_string())
    }
}

#[derive(sqlx::FromRow)]
struct PolicyAuthorityRow {
    extension_id: String,
    extension_version: String,
    manifest: SqlxJson<serde_json::Value>,
}

#[derive(sqlx::FromRow)]
struct TaskPolicyAuthorityRow {
    state: String,
    requires_human: bool,
    updated_at: chrono::DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct TenantEffectPolicyRow {
    decision: String,
    policy_digest: String,
    state_version: i64,
}

fn decision_name(decision: AuthoritativePolicyDecision) -> &'static str {
    match decision {
        AuthoritativePolicyDecision::Allow => "allow",
        AuthoritativePolicyDecision::RequireHumanApproval => "require_human_approval",
        AuthoritativePolicyDecision::Deny => "deny",
    }
}

fn parse_decision(
    value: &str,
) -> Result<AuthoritativePolicyDecision, ExtensionPolicyProjectionError> {
    match value {
        "allow" => Ok(AuthoritativePolicyDecision::Allow),
        "require_human_approval" => Ok(AuthoritativePolicyDecision::RequireHumanApproval),
        "deny" => Ok(AuthoritativePolicyDecision::Deny),
        _ => Err(ExtensionPolicyProjectionError::Invalid(format!(
            "stored tenant extension effect decision is invalid: {value}"
        ))),
    }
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

/// Non-overridable host baseline. Sensitive financial, permission,
/// destructive, externally mutating, and communication effects cannot become
/// executable without exact human evidence. `ExternalMutation` and
/// `CommunicationEffect` joined the require-human arm on 2026-09-15 (review
/// finding AG-6): before that, an extension capability declared as an
/// external send or an external write was allowed unless a tenant wrote an
/// override row, which made the safe default depend on paperwork.
#[must_use]
pub const fn core_effect_decision(effect: EffectClass) -> AuthoritativePolicyDecision {
    match effect {
        EffectClass::FinancialEffect
        | EffectClass::IdentityOrPermissionChange
        | EffectClass::DestructiveEffect
        | EffectClass::ExternalMutation
        | EffectClass::CommunicationEffect => AuthoritativePolicyDecision::RequireHumanApproval,
        _ => AuthoritativePolicyDecision::Allow,
    }
}

pub async fn record_tenant_effect_policy(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    capability: &str,
    effect: EffectClass,
    decision: AuthoritativePolicyDecision,
    expected_state_version: Option<i64>,
    actor: &str,
    reason: &str,
) -> Result<(), ExtensionPolicyProjectionError> {
    if capability.is_empty() || actor.trim().is_empty() || reason.trim().is_empty() {
        return Err(ExtensionPolicyProjectionError::Invalid(
            "tenant effect policy capability, actor, and reason are required".into(),
        ));
    }
    let effect = effect_name(effect);
    let decision = decision_name(decision);
    let policy_digest = canonical_input_digest(&serde_json::json!({
        "schema": "hsm.company_os.extension_effect_policy.v1",
        "companyId": company_id,
        "capability": capability,
        "effect": effect,
        "decision": decision,
    }));
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let current: Option<i64> = sqlx::query_scalar(
        r#"SELECT state_version
             FROM company_extension_effect_policies
            WHERE company_id=$1 AND capability=$2 AND effect=$3
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(capability)
    .bind(effect)
    .fetch_optional(&mut *tx)
    .await?;
    let next_version = match (current, expected_state_version) {
        (None, None | Some(0)) => 1,
        (Some(current), Some(expected)) if current == expected => current + 1,
        _ => {
            return Err(ExtensionPolicyProjectionError::Refused(
                "tenant effect policy CAS is stale or missing".into(),
            ));
        }
    };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id,actor,origin,action,subject_type,subject_id,payload)
           VALUES ($1,$2,'system','authored_extension_effect_policy_recorded',
                   'company_extension_effect_policy',$3,$4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(format!("{capability}:{effect}"))
    .bind(serde_json::json!({
        "schema": "hsm.company_os.extension_effect_policy_receipt.v1",
        "capability": capability,
        "effect": effect,
        "decision": decision,
        "state_version": next_version,
        "policy_digest": policy_digest,
        "reason": reason,
    }))
    .fetch_one(&mut *tx)
    .await?;
    if next_version == 1 {
        sqlx::query(
            r#"INSERT INTO company_extension_effect_policies
                   (company_id,capability,effect,decision,state_version,policy_digest,
                    latest_receipt_id)
               VALUES ($1,$2,$3,$4,1,$5,$6)"#,
        )
        .bind(company_id)
        .bind(capability)
        .bind(effect)
        .bind(decision)
        .bind(&policy_digest)
        .bind(receipt_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            r#"UPDATE company_extension_effect_policies
                  SET decision=$4,state_version=$5,policy_digest=$6,
                      latest_receipt_id=$7,updated_at=clock_timestamp()
                WHERE company_id=$1 AND capability=$2 AND effect=$3
                  AND state_version=$8"#,
        )
        .bind(company_id)
        .bind(capability)
        .bind(effect)
        .bind(decision)
        .bind(next_version)
        .bind(&policy_digest)
        .bind(receipt_id)
        .bind(next_version - 1)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        r#"INSERT INTO company_extension_effect_policy_events
               (company_id,capability,effect,sequence,decision,policy_digest,
                receipt_id,actor,reason)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)"#,
    )
    .bind(company_id)
    .bind(capability)
    .bind(effect)
    .bind(next_version)
    .bind(decision)
    .bind(policy_digest)
    .bind(receipt_id)
    .bind(actor)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Current task state and the trusted manifest may require approval, but the
/// existing task decision receipt is not bound to one extension invocation and
/// effect identity. Therefore this projection never infers `Approved`.
#[must_use]
pub fn authoritative_decisions(
    manifest_approval: ApprovalMode,
    task_state: Option<&str>,
    task_requires_human: Option<bool>,
) -> AuthoritativeEffectDecisions {
    let extension_requirement = AuthoritativePolicyDecision::from(manifest_approval);
    let task_decision = match (task_state, task_requires_human) {
        (None, None) => AuthoritativePolicyDecision::Allow,
        (Some("open" | "in_progress"), Some(true))
        | (Some("blocked" | "waiting_admin"), Some(_)) => {
            AuthoritativePolicyDecision::RequireHumanApproval
        }
        (Some("open" | "in_progress"), Some(false)) => AuthoritativePolicyDecision::Allow,
        // A token remains referentially valid after its task becomes terminal.
        // New irreversible effects do not: terminal and unknown task states are
        // an absorbing authoritative denial.
        (Some(_), Some(_)) | (None, Some(_)) | (Some(_), None) => AuthoritativePolicyDecision::Deny,
    };
    let human_decision = if extension_requirement
        == AuthoritativePolicyDecision::RequireHumanApproval
        || task_decision == AuthoritativePolicyDecision::RequireHumanApproval
    {
        HumanPolicyDecision::Pending
    } else {
        HumanPolicyDecision::NotRequired
    };
    AuthoritativeEffectDecisions {
        extension_requirement,
        task_decision,
        human_decision,
    }
}

pub async fn compose_effect_policy_tx(
    tx: &mut Transaction<'_, Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    effect: &ExtensionEffect,
    advice: &[ExtensionPolicyAdvice],
) -> Result<EffectiveExtensionPolicy, ExtensionPolicyProjectionError> {
    let composed = compose_effect_policy_input_tx(tx, context, extension_row_id, effect).await?;
    compose_extension_policy(&composed.input, composed.human_decision, advice).map_err(Into::into)
}

pub async fn compose_effect_policy_input_tx(
    tx: &mut Transaction<'_, Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    effect: &ExtensionEffect,
) -> Result<ComposedEffectPolicyInput, ExtensionPolicyProjectionError> {
    let row = sqlx::query_as::<_, PolicyAuthorityRow>(
        r#"SELECT extension.extension_id,
                  extension.version AS extension_version,
                  extension.manifest
             FROM company_extensions extension
            WHERE extension.id=$1 AND extension.company_id=$2
              AND extension.status='trusted'
            FOR SHARE OF extension"#,
    )
    .bind(extension_row_id)
    .bind(context.company_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        ExtensionPolicyProjectionError::Refused(
            "policy projection requires the current trusted extension row".into(),
        )
    })?;
    // Lock the exact task row separately. A concurrent task-gate or state
    // update must commit before composition can observe and authorize it.
    let task = if let Some(task_id) = context.task_id {
        Some(
            sqlx::query_as::<_, TaskPolicyAuthorityRow>(
                r#"SELECT state,requires_human,updated_at
                     FROM tasks
                    WHERE company_id=$1 AND id=$2
                    FOR SHARE"#,
            )
            .bind(context.company_id)
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                ExtensionPolicyProjectionError::Refused(
                    "policy projection cannot resolve the token task in its company".into(),
                )
            })?,
        )
    } else {
        None
    };
    let tenant_policy = sqlx::query_as::<_, TenantEffectPolicyRow>(
        r#"SELECT decision,policy_digest,state_version
             FROM company_extension_effect_policies
            WHERE company_id=$1 AND capability=$2 AND effect=$3
            FOR SHARE"#,
    )
    .bind(context.company_id)
    .bind(&effect.capability)
    .bind(effect_name(effect.effect))
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        ExtensionPolicyProjectionError::Refused(
            "tenant extension effect policy is not provisioned for this capability and effect"
                .into(),
        )
    })?;
    let expected_policy_digest = canonical_input_digest(&serde_json::json!({
        "schema": "hsm.company_os.extension_effect_policy.v1",
        "companyId": context.company_id,
        "capability": effect.capability,
        "effect": effect_name(effect.effect),
        "decision": tenant_policy.decision,
    }));
    if tenant_policy.policy_digest != expected_policy_digest {
        return Err(ExtensionPolicyProjectionError::Refused(
            "tenant extension effect policy digest does not match its projection".into(),
        ));
    }
    let tenant_decision = parse_decision(&tenant_policy.decision)?;
    if row.extension_id != effect.extension_id || row.extension_version != effect.extension_version
    {
        return Err(ExtensionPolicyProjectionError::Refused(
            "policy projection extension identity does not match the effect".into(),
        ));
    }
    let manifest =
        serde_json::from_value::<ExtensionManifest>(row.manifest.0).map_err(|error| {
            ExtensionPolicyProjectionError::Invalid(format!(
                "trusted extension manifest cannot be decoded: {error}"
            ))
        })?;
    manifest
        .validate()
        .map_err(|error| ExtensionPolicyProjectionError::Invalid(error.to_string()))?;
    let authoritative = authoritative_decisions(
        manifest.spec.governance.human_approval,
        task.as_ref().map(|task| task.state.as_str()),
        task.as_ref().map(|task| task.requires_human),
    );
    let effect_envelope = serde_json::to_value(effect).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "extension effect cannot be canonicalized for policy: {error}"
        ))
    })?;
    Ok(ComposedEffectPolicyInput {
        input: ExtensionPolicyInput {
            schema: EXTENSION_POLICY_INPUT_SCHEMA.into(),
            company_id: context.company_id,
            task_id: context.task_id,
            run_id: context.run_id,
            invocation_id: effect.invocation_id,
            operation_id: effect.operation_id,
            extension_id: effect.extension_id.clone(),
            extension_version: effect.extension_version.clone(),
            capability: effect.capability.clone(),
            effect: effect.effect,
            resource: effect.resource.clone(),
            idempotency_key_digest: canonical_input_digest(&serde_json::json!(
                effect.idempotency_key
            )),
            effect_input_digest: effect.input_digest.clone(),
            prepared_effect_digest: canonical_input_digest(&effect.prepared_effect),
            effect_envelope_digest: canonical_input_digest(&effect_envelope),
            tenant_policy_state_version: tenant_policy.state_version,
            tenant_policy_digest: tenant_policy.policy_digest,
            task_authority_digest: task.as_ref().map(|task| {
                canonical_input_digest(&serde_json::json!({
                    "taskId": context.task_id,
                    "state": task.state,
                    "requiresHuman": task.requires_human,
                    // PostgreSQL stores task authority at microsecond
                    // precision. Bind that integer representation so the SQL
                    // guard can independently reconstruct the exact digest
                    // without relying on driver-specific timestamp strings.
                    "updatedAtMicros": task.updated_at.timestamp_micros(),
                }))
            }),
            core_decision: core_effect_decision(effect.effect),
            tenant_decision,
            extension_requirement: authoritative.extension_requirement,
            task_decision: authoritative.task_decision,
        },
        human_decision: authoritative.human_decision,
        task_authority_state: task.as_ref().map(|task| task.state.clone()),
        task_authority_requires_human: task.as_ref().map(|task| task.requires_human),
        task_authority_updated_at: task.as_ref().map(|task| task.updated_at),
    })
}

pub async fn create_effect_policy_challenge_tx(
    tx: &mut Transaction<'_, Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
) -> Result<(ExtensionPolicyChallenge, ExtensionPolicyInput), ExtensionPolicyProjectionError> {
    let composed = compose_effect_policy_input_tx(tx, context, extension_row_id, effect).await?;
    let input_digest = composed.input.canonical_digest()?;
    let challenge_id = Uuid::new_v4();
    let expires_at = Utc::now() + Duration::minutes(5);
    let token_id = Uuid::parse_str(&token.token_id).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "capability token id is not a UUID: {error}"
        ))
    })?;
    let effect_envelope = serde_json::to_value(effect).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "extension effect cannot be canonicalized for challenge: {error}"
        ))
    })?;
    let policy_input = serde_json::to_value(&composed.input).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "extension policy input cannot be canonicalized: {error}"
        ))
    })?;
    let row: (Uuid, chrono::DateTime<Utc>) = sqlx::query_as(
        r#"SELECT challenge_id,expires_at
              FROM company_create_extension_effect_policy_challenge($1,$2,$3)"#,
    )
    .bind(SqlxJson(serde_json::json!({
        "challengeId": challenge_id,
        "companyId": context.company_id,
        "authorityTokenId": token_id,
        "extensionRowId": extension_row_id,
        "principalId": context.principal_id,
        "taskId": context.task_id,
        "runId": context.run_id,
        "invocationId": effect.invocation_id,
        "operationId": effect.operation_id,
        "extensionId": effect.extension_id,
        "extensionVersion": effect.extension_version,
        "capability": effect.capability,
        "effect": effect_name(effect.effect),
        "resource": effect.resource,
        "idempotencyKey": effect.idempotency_key,
        "inputDigest": effect.input_digest,
        "preparedEffect": effect.prepared_effect,
        "policyInputDigest": input_digest,
        "tenantPolicyStateVersion": composed.input.tenant_policy_state_version,
        "tenantPolicyDigest": composed.input.tenant_policy_digest,
        "taskAuthorityDigest": composed.input.task_authority_digest,
        "taskAuthorityState": composed.task_authority_state,
        "taskAuthorityRequiresHuman": composed.task_authority_requires_human,
        "taskAuthorityUpdatedAt": composed.task_authority_updated_at,
        "coreDecision": decision_name(composed.input.core_decision),
        "tenantDecision": decision_name(composed.input.tenant_decision),
        "extensionRequirement": decision_name(composed.input.extension_requirement),
        "taskDecision": decision_name(composed.input.task_decision),
        "expiresAt": expires_at,
    })))
    .bind(SqlxJson(effect_envelope))
    .bind(SqlxJson(policy_input))
    .fetch_one(&mut **tx)
    .await?;
    Ok((
        ExtensionPolicyChallenge {
            schema: EXTENSION_POLICY_CHALLENGE_SCHEMA.into(),
            challenge_id: row.0,
            input_digest,
            approval_required: authoritative_approval_required(&composed.input),
            expires_at: row.1,
        },
        composed.input,
    ))
}

fn policy_result_digest(
    policy: &EffectiveExtensionPolicy,
) -> Result<String, ExtensionPolicyProjectionError> {
    serde_json::to_value(policy)
        .map(|value| canonical_input_digest(&value))
        .map_err(|error| ExtensionPolicyProjectionError::Invalid(error.to_string()))
}

pub async fn authorize_effect_policy_tx(
    tx: &mut Transaction<'_, Postgres>,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    challenge_id: Uuid,
    advice: &[ExtensionPolicyAdvice],
) -> Result<ExtensionPolicyAuthorization, ExtensionPolicyProjectionError> {
    let token_id = Uuid::parse_str(&token.token_id).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "capability token id is not a UUID: {error}"
        ))
    })?;
    let row = sqlx::query(
        r#"SELECT effect_envelope,policy_input,policy_input_digest,operation_id,
                  expires_at
             FROM company_extension_effect_policy_challenges
            WHERE company_id=$1 AND challenge_id=$2
              AND authority_token_id=$3 AND extension_row_id=$4
              AND principal_id=$5
              AND task_id IS NOT DISTINCT FROM $6
              AND run_id IS NOT DISTINCT FROM $7
              AND consumed_at IS NULL AND invalidated_at IS NULL
              AND expires_at>clock_timestamp()
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(token_id)
    .bind(extension_row_id)
    .bind(context.principal_id)
    .bind(context.task_id)
    .bind(context.run_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        ExtensionPolicyProjectionError::Refused(
            "policy challenge is missing, expired, consumed, or mismatched".into(),
        )
    })?;
    use sqlx::Row;
    let effect = serde_json::from_value::<ExtensionEffect>(
        row.get::<SqlxJson<serde_json::Value>, _>("effect_envelope")
            .0,
    )
    .map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "stored policy challenge effect is invalid: {error}"
        ))
    })?;
    let input = serde_json::from_value::<ExtensionPolicyInput>(
        row.get::<SqlxJson<serde_json::Value>, _>("policy_input").0,
    )
    .map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "stored policy challenge input is invalid: {error}"
        ))
    })?;
    let current = compose_effect_policy_input_tx(tx, context, extension_row_id, &effect).await?;
    let current_digest = current.input.canonical_digest()?;
    if current.input != input || current_digest != row.get::<String, _>("policy_input_digest") {
        return Err(ExtensionPolicyProjectionError::Refused(
            "authoritative policy changed after challenge".into(),
        ));
    }
    let durable_authority: bool = sqlx::query_scalar(
        r#"SELECT company_extension_effect_authority_valid(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"#,
    )
    .bind(context.company_id)
    .bind(token_id)
    .bind(extension_row_id)
    .bind(context.principal_id)
    .bind(context.task_id)
    .bind(context.run_id)
    .bind(&effect.extension_id)
    .bind(&effect.extension_version)
    .bind(&effect.capability)
    .bind(effect_name(effect.effect))
    .bind(SqlxJson(&effect.resource))
    .fetch_one(&mut **tx)
    .await?;
    if !durable_authority {
        return Err(ExtensionPolicyProjectionError::Refused(
            "extension effect authority changed before final policy authorization".into(),
        ));
    }
    let (canonical_advice, advice_digest) = canonical_policy_advice(&input, advice)?;
    let bound: (SqlxJson<Vec<ExtensionPolicyAdvice>>, String) = sqlx::query_as(
        r#"SELECT policy_advice,policy_advice_digest
             FROM company_extension_effect_policy_challenges
            WHERE company_id=$1 AND challenge_id=$2
              AND policy_advice IS NOT NULL AND policy_advice_digest IS NOT NULL
              AND consumed_at IS NULL AND invalidated_at IS NULL
              AND expires_at>clock_timestamp()
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| {
        ExtensionPolicyProjectionError::Refused(
            "policy advice must be bound to the challenge before final authorization".into(),
        )
    })?;
    if bound.0 .0 != canonical_advice || bound.1 != advice_digest {
        return Err(ExtensionPolicyProjectionError::Refused(
            "final authorization advice does not match the challenge-bound advice".into(),
        ));
    }
    let approval: Option<(Uuid, String)> = sqlx::query_as(
        r#"SELECT approval_id,decision
             FROM company_extension_effect_human_approvals
            WHERE company_id=$1 AND challenge_id=$2 AND operation_id=$3
              AND effect_principal_id=$4 AND policy_input_digest=$5
              AND policy_advice_digest=$6 AND consumed_at IS NULL
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(effect.operation_id)
    .bind(context.principal_id)
    .bind(&current_digest)
    .bind(&advice_digest)
    .fetch_optional(&mut **tx)
    .await?;
    let human_decision = match approval.as_ref().map(|(_, decision)| decision.as_str()) {
        Some("approved") => HumanPolicyDecision::Approved,
        Some("denied") => HumanPolicyDecision::Denied,
        Some(other) => {
            return Err(ExtensionPolicyProjectionError::Invalid(format!(
                "stored extension effect approval decision is invalid: {other}"
            )))
        }
        None if authoritative_approval_required(&input)
            || canonical_advice.iter().any(|item| {
                item.decision
                    == hsm_api_contract::extension_policy::ExtensionPolicyAdviceDecision::RequireHumanApproval
            }) => HumanPolicyDecision::Pending,
        None => HumanPolicyDecision::NotRequired,
    };
    let policy = compose_extension_policy(&input, human_decision, &canonical_advice)?;
    if policy.decision != EffectivePolicyDecision::Allow {
        if policy.decision == EffectivePolicyDecision::RequireHumanApproval {
            return Err(ExtensionPolicyProjectionError::ApprovalRequired(
                ExtensionPolicyApprovalRequired {
                    code: "approval_required".into(),
                    challenge_id,
                    input_digest: current_digest,
                    advice_digest,
                    expires_at: row.get("expires_at"),
                },
            ));
        }
        return Err(ExtensionPolicyProjectionError::Refused(format!(
            "effective extension policy is {:?}",
            policy.decision
        )));
    }
    let approval_id = approval.as_ref().map(|(approval_id, _)| *approval_id);
    let tool_name = effect
        .capability
        .strip_prefix("tool:")
        .unwrap_or(&effect.capability);
    let (sealed_tool_policy, guardrail_contract_digest) = match context.run_id {
        Some(run_id) => {
            let contract = company_os_core::guardrail_contract::load_effective_guardrails_tx(
                tx,
                context.company_id,
                run_id,
            )
            .await?
            .ok_or_else(|| {
                ExtensionPolicyProjectionError::Refused(
                    "run-bound extension effect has no sealed guardrail contract".into(),
                )
            })?;
            let digest = contract.digest.clone();
            (
                super::effective_guardrails::tool_decision_from_contract(&contract, tool_name),
                Some(digest),
            )
        }
        None => (
            hsm_agent_tools::ToolPolicyDecision::allow(
                "company_os.extension_effect_scope",
                "extension_effect_is_not_run_bound",
                "the extension effect is governed outside an agent run",
            ),
            None,
        ),
    };
    let typed_tool_policy = hsm_agent_tools::ToolPolicyDecision::compose([
        hsm_agent_tools::ToolPolicyDecision::allow(
            "company_os.extension_effect_policy",
            "extension_effect_policy_allowed",
            "the authoritative extension effect policy allowed this operation",
        ),
        sealed_tool_policy,
    ]);
    let typed_tool_policy = match typed_tool_policy.disposition {
        hsm_agent_tools::ToolPolicyDisposition::Allow => typed_tool_policy,
        hsm_agent_tools::ToolPolicyDisposition::Deny => {
            return Err(ExtensionPolicyProjectionError::Refused(
                "sealed run tool policy denied the extension effect".into(),
            ));
        }
        hsm_agent_tools::ToolPolicyDisposition::Prompt
            if human_decision == HumanPolicyDecision::Approved =>
        {
            typed_tool_policy.resolve_prompt_with_approval(
                "company_os.extension_effect_human_approval",
                "extension_effect_approval_allowed",
                "the signed extension-effect approval allowed this exact challenge",
                approval_id.map(|id| id.to_string()),
            )
        }
        hsm_agent_tools::ToolPolicyDisposition::Prompt => {
            return Err(ExtensionPolicyProjectionError::ApprovalRequired(
                ExtensionPolicyApprovalRequired {
                    code: "approval_required".into(),
                    challenge_id,
                    input_digest: current_digest,
                    advice_digest,
                    expires_at: row.get("expires_at"),
                },
            ));
        }
    };
    let result_digest = policy_result_digest(&policy)?;
    let expires_at = std::cmp::min(
        row.get::<chrono::DateTime<Utc>, _>("expires_at"),
        Utc::now() + Duration::minutes(2),
    );
    // The executor cannot insert or amend authorization rows directly. This
    // definer serializes issuance/reissuance and copies identity from the
    // database-owned challenge before the trigger recomputes its evidence.
    let stored: (Uuid, chrono::DateTime<Utc>) = sqlx::query_as(
        r#"SELECT authorization_id,expires_at
              FROM company_issue_extension_effect_policy_authorization(
                  $1,$2,$3,$4,$5,$6,$7,$8,$9
              )"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(SqlxJson(&canonical_advice))
    .bind(&advice_digest)
    .bind(SqlxJson(&policy))
    .bind(&result_digest)
    .bind(match human_decision {
        HumanPolicyDecision::NotRequired => "not_required",
        HumanPolicyDecision::Approved => "approved",
        HumanPolicyDecision::Pending => "pending",
        HumanPolicyDecision::Denied => "denied",
    })
    .bind(approval_id)
    .bind(expires_at)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,'extension_host','extension_effect_tool_policy_resolved',
                  'company_extension_effect',$2,$3,'info','system')"#,
    )
    .bind(context.company_id)
    .bind(effect.operation_id.to_string())
    .bind(SqlxJson(serde_json::json!({
        "schema": "hsm.company_os.extension_effect_tool_policy.v1",
        "operation_id": effect.operation_id,
        "run_id": context.run_id,
        "capability": effect.capability,
        "tool": tool_name,
        "guardrail_contract_digest": guardrail_contract_digest,
        "tool_policy": {
            "schema": typed_tool_policy.schema,
            "disposition": typed_tool_policy.disposition,
            "evidence": typed_tool_policy.decisive_evidence().into_iter().map(|evidence| serde_json::json!({
                "source": evidence.source,
                "reason_code": evidence.reason_code,
                "approval_request_id": evidence.approval_request_id,
            })).collect::<Vec<_>>(),
        },
        "arguments_excluded": true,
    })))
    .execute(&mut **tx)
    .await?;
    Ok(ExtensionPolicyAuthorization {
        schema: EXTENSION_POLICY_AUTHORIZATION_SCHEMA.into(),
        authorization_id: stored.0,
        challenge_id,
        input_digest: current_digest,
        advice_digest,
        result_digest,
        human_approval_id: approval_id,
        expires_at: stored.1,
    })
}

pub async fn authorize_effect_policy(
    executor_pool: &sqlx::PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    challenge_id: Uuid,
    advice: &[ExtensionPolicyAdvice],
    _approval_id: Option<Uuid>,
) -> Result<ExtensionPolicyAuthorization, ExtensionPolicyProjectionError> {
    let mut tx =
        company_os_core::database::begin_tenant_transaction(executor_pool, context.company_id)
            .await?;
    let authorization = authorize_effect_policy_tx(
        &mut tx,
        context,
        extension_row_id,
        token,
        challenge_id,
        advice,
    )
    .await?;
    tx.commit().await?;
    Ok(authorization)
}

pub async fn bind_effect_policy_advice(
    executor_pool: &sqlx::PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    challenge_id: Uuid,
    advice: &[ExtensionPolicyAdvice],
) -> Result<String, ExtensionPolicyProjectionError> {
    for item in advice {
        if item.policy_extension_id != token.extension_id
            || item.policy_extension_version != token.extension_version
        {
            return Err(ExtensionPolicyProjectionError::Invalid(
                "policy advice attribution must match the invoking token identity".into(),
            ));
        }
    }
    let mut tx =
        company_os_core::database::begin_tenant_transaction(executor_pool, context.company_id)
            .await?;
    let token_id = Uuid::parse_str(&token.token_id).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "capability token id is not a UUID: {error}"
        ))
    })?;
    let input_value: SqlxJson<serde_json::Value> = sqlx::query_scalar(
        r#"SELECT policy_input
             FROM company_extension_effect_policy_challenges
            WHERE company_id=$1 AND challenge_id=$2
              AND authority_token_id=$3 AND extension_row_id=$4
              AND principal_id=$5
              AND task_id IS NOT DISTINCT FROM $6
              AND run_id IS NOT DISTINCT FROM $7
              AND consumed_at IS NULL AND invalidated_at IS NULL
              AND expires_at>clock_timestamp()
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(token_id)
    .bind(extension_row_id)
    .bind(context.principal_id)
    .bind(context.task_id)
    .bind(context.run_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ExtensionPolicyProjectionError::Refused(
            "policy challenge is missing, expired, consumed, or mismatched".into(),
        )
    })?;
    let input = serde_json::from_value::<ExtensionPolicyInput>(input_value.0).map_err(|error| {
        ExtensionPolicyProjectionError::Invalid(format!(
            "stored policy challenge input is invalid: {error}"
        ))
    })?;
    let (canonical, digest) = canonical_policy_advice(&input, advice)?;
    let bound: (SqlxJson<Vec<ExtensionPolicyAdvice>>, String) = sqlx::query_as(
        r#"SELECT policy_advice,policy_advice_digest
              FROM company_bind_extension_effect_policy_advice($1,$2,$3)"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(SqlxJson(&canonical))
    .fetch_one(&mut *tx)
    .await?;
    if bound.0 .0 != canonical || bound.1 != digest {
        return Err(ExtensionPolicyProjectionError::Refused(
            "database policy advice canonicalization disagrees with the contract".into(),
        ));
    }
    tx.commit().await?;
    Ok(digest)
}

pub async fn record_effect_human_approval(
    executor_pool: &sqlx::PgPool,
    context: CapabilityTokenContext,
    challenge_id: Uuid,
    actor: &str,
    decision: &str,
    ceremony_id: Uuid,
    response: &PublicKeyCredential,
) -> Result<Uuid, ExtensionPolicyProjectionError> {
    let decision = match decision.trim().to_ascii_lowercase().as_str() {
        "approve" | "approved" => "approved",
        "deny" | "denied" | "reject" | "rejected" => "denied",
        _ => {
            return Err(ExtensionPolicyProjectionError::Invalid(
                "extension effect human decision must be approved or denied".into(),
            ));
        }
    };
    let mut tx =
        company_os_core::database::begin_tenant_transaction(executor_pool, context.company_id)
            .await?;
    let row = sqlx::query(
        r#"SELECT operation_id,principal_id,policy_input_digest,policy_advice_digest
             FROM company_extension_effect_policy_challenges
            WHERE company_id=$1 AND challenge_id=$2
              AND principal_id=$3 AND consumed_at IS NULL
              AND invalidated_at IS NULL
              AND expires_at>clock_timestamp() AND policy_advice_digest IS NOT NULL
            FOR UPDATE"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(context.principal_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ExtensionPolicyProjectionError::Refused(
            "extension effect challenge is missing, expired, consumed, mismatched, or has no bound advice".into(),
        )
    })?;
    use sqlx::Row;
    let operation_id = row.get::<Uuid, _>("operation_id");
    let policy_input_digest = row.get::<String, _>("policy_input_digest");
    let policy_advice_digest = row.get::<String, _>("policy_advice_digest");
    let payload = super::webauthn_api::extension_effect_approval_signing_payload(
        challenge_id,
        operation_id,
        context.principal_id,
        &policy_input_digest,
        &policy_advice_digest,
        decision,
    );
    let assertion = super::webauthn_api::verify_and_consume_authentication_tx(
        &mut tx,
        context.company_id,
        ceremony_id,
        response,
        &super::event_signatures::payload_digest(&payload),
    )
    .await
    .map_err(ExtensionPolicyProjectionError::Refused)?;
    if assertion.principal != actor {
        return Err(ExtensionPolicyProjectionError::Refused(
            "WebAuthn assertion belongs to a different principal".into(),
        ));
    }
    let approval_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_extension_effect_human_approvals(
               company_id,challenge_id,operation_id,effect_principal_id,
               policy_input_digest,policy_advice_digest,principal,decision,
               webauthn_key_id,webauthn_credential_id,webauthn_counter,
               webauthn_ceremony_id,webauthn_payload_digest,webauthn_response)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
           RETURNING approval_id"#,
    )
    .bind(context.company_id)
    .bind(challenge_id)
    .bind(operation_id)
    .bind(context.principal_id)
    .bind(&policy_input_digest)
    .bind(&policy_advice_digest)
    .bind(&assertion.principal)
    .bind(decision)
    .bind(&assertion.key_id)
    .bind(&assertion.credential_id)
    .bind(i64::from(assertion.counter))
    .bind(assertion.ceremony_id)
    .bind(&assertion.payload_digest)
    .bind(SqlxJson(assertion.response))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(approval_id)
}

pub async fn create_effect_policy_challenge(
    executor_pool: &sqlx::PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    effect: &ExtensionEffect,
) -> Result<ExtensionPolicyChallenge, ExtensionPolicyProjectionError> {
    let mut tx =
        company_os_core::database::begin_tenant_transaction(executor_pool, context.company_id)
            .await?;
    let (challenge, _) =
        create_effect_policy_challenge_tx(&mut tx, context, extension_row_id, token, effect)
            .await?;
    tx.commit().await?;
    Ok(challenge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_api_contract::extension::ApprovalMode;
    use hsm_api_contract::extension_policy::{AuthoritativePolicyDecision, HumanPolicyDecision};

    #[test]
    fn authoritative_projection_never_infers_effect_bound_approval() {
        let projected = authoritative_decisions(ApprovalMode::Always, Some("open"), Some(false));
        assert_eq!(
            projected.extension_requirement,
            AuthoritativePolicyDecision::RequireHumanApproval
        );
        assert_eq!(projected.task_decision, AuthoritativePolicyDecision::Allow);
        assert_eq!(projected.human_decision, HumanPolicyDecision::Pending);

        let task_gated = authoritative_decisions(ApprovalMode::Never, Some("open"), Some(true));
        assert_eq!(
            task_gated.task_decision,
            AuthoritativePolicyDecision::RequireHumanApproval
        );
        assert_eq!(task_gated.human_decision, HumanPolicyDecision::Pending);

        let terminal = authoritative_decisions(ApprovalMode::Never, Some("cancelled"), Some(false));
        assert_eq!(terminal.task_decision, AuthoritativePolicyDecision::Deny);
        assert_eq!(terminal.human_decision, HumanPolicyDecision::NotRequired);
    }
}
