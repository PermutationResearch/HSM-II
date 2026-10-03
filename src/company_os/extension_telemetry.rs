//! Host-owned, append-only universal-extension outcome telemetry.
//!
//! Callers cannot attach arbitrary JSON. Company OS records only the closed
//! contract after the database-bound invocation token and canonical extension
//! row have been revalidated. Proprietary attempt evidence remains digest-only.

use chrono::Utc;
use hsm_api_contract::extension::{
    CapabilityToken, EffectClass, ExtensionRoutingMode, ExtensionTelemetry,
    ExtensionTelemetryEventType, ExtensionTerminalStatus, ExtensionVerifierStatus,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use super::extension_trust::{CapabilityTokenContext, verify_capability_token_tx};

#[derive(Debug)]
pub enum ExtensionTelemetryError {
    Db(sqlx::Error),
    Invalid(String),
    Unauthorized(String),
}

impl std::fmt::Display for ExtensionTelemetryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(formatter, "extension telemetry database error: {error}"),
            Self::Invalid(message) => write!(formatter, "invalid extension telemetry: {message}"),
            Self::Unauthorized(message) => {
                write!(formatter, "unauthorized extension telemetry: {message}")
            }
        }
    }
}

impl std::error::Error for ExtensionTelemetryError {}

impl From<sqlx::Error> for ExtensionTelemetryError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionTelemetryRecord {
    pub telemetry: ExtensionTelemetry,
    pub recorded_at: chrono::DateTime<Utc>,
}

pub async fn record_extension_telemetry(
    pool: &PgPool,
    context: CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    telemetry: ExtensionTelemetry,
) -> Result<ExtensionTelemetryRecord, ExtensionTelemetryError> {
    telemetry
        .validate()
        .map_err(|error| ExtensionTelemetryError::Invalid(error.to_string()))?;
    validate_scope(context, token, &telemetry)?;
    let token_id = Uuid::parse_str(&token.token_id).map_err(|_| {
        ExtensionTelemetryError::Unauthorized("capability token id is not a UUID".into())
    })?;
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(context.company_id)
        .execute(&mut *tx)
        .await?;
    verify_capability_token_tx(&mut tx, extension_row_id, context, token, Utc::now())
        .await
        .map_err(|error| ExtensionTelemetryError::Unauthorized(error.to_string()))?;

    let effect = effect_name(telemetry.effect);
    let event_type = event_type_name(telemetry.event_type);
    let routing_mode = routing_mode_name(telemetry.routing_mode);
    let terminal_status = terminal_status_name(telemetry.terminal_status);
    let verifier_status = verifier_status_name(telemetry.verifier_status);
    let recorded_at: chrono::DateTime<Utc> = sqlx::query_scalar(
        r#"SELECT company_record_extension_telemetry(
               $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,
               $16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30
           )"#,
    )
    .bind(telemetry.event_id)
    .bind(telemetry.company_id)
    .bind(telemetry.task_id)
    .bind(telemetry.run_id)
    .bind(telemetry.invocation_id)
    .bind(token_id)
    .bind(extension_row_id)
    .bind(context.principal_id)
    .bind(token.generation_epoch)
    .bind(&telemetry.extension_id)
    .bind(&telemetry.extension_version)
    .bind(to_i64("sequence", telemetry.sequence)?)
    .bind(to_i64("attempt", telemetry.attempt)?)
    .bind(event_type)
    .bind(&telemetry.capability)
    .bind(effect)
    .bind(routing_mode)
    .bind(telemetry.occurred_at)
    .bind(to_i64("latencyMicros", telemetry.latency_micros)?)
    .bind(to_i64("costMicrounits", telemetry.cost_microunits)?)
    .bind(to_i64("retryCount", telemetry.retry_count)?)
    .bind(to_i64(
        "humanInterventionCount",
        telemetry.human_intervention_count,
    )?)
    .bind(terminal_status)
    .bind(telemetry.quality_millis.map(i32::from))
    .bind(verifier_status)
    .bind(telemetry.failure_code.as_deref())
    .bind(&telemetry.context_digest)
    .bind(&telemetry.trajectory_digest)
    .bind(telemetry.correction_digest.as_deref())
    .bind(telemetry.verifier_evidence_digest.as_deref())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(ExtensionTelemetryRecord {
        telemetry,
        recorded_at,
    })
}

fn validate_scope(
    context: CapabilityTokenContext,
    token: &CapabilityToken,
    telemetry: &ExtensionTelemetry,
) -> Result<(), ExtensionTelemetryError> {
    if telemetry.company_id != context.company_id
        || telemetry.task_id != context.task_id
        || telemetry.run_id
            != context.run_id.ok_or_else(|| {
                ExtensionTelemetryError::Unauthorized(
                    "extension telemetry requires a run-bound token".into(),
                )
            })?
        || telemetry.company_id != token.company_id
        || telemetry.task_id != token.task_id
        || telemetry.run_id
            != token.run_id.ok_or_else(|| {
                ExtensionTelemetryError::Unauthorized(
                    "extension telemetry requires a run-bound token".into(),
                )
            })?
        || telemetry.extension_id != token.extension_id
        || telemetry.extension_version != token.extension_version
    {
        return Err(ExtensionTelemetryError::Unauthorized(
            "telemetry identity does not match the invocation token".into(),
        ));
    }
    if !token
        .grants
        .iter()
        .any(|grant| grant.capability == telemetry.capability && grant.effect == telemetry.effect)
    {
        return Err(ExtensionTelemetryError::Unauthorized(
            "telemetry capability and effect are not granted by the invocation token".into(),
        ));
    }
    Ok(())
}

fn to_i64(field: &str, value: u64) -> Result<i64, ExtensionTelemetryError> {
    i64::try_from(value)
        .map_err(|_| ExtensionTelemetryError::Invalid(format!("{field} exceeds PostgreSQL BIGINT")))
}

const fn effect_name(value: EffectClass) -> &'static str {
    match value {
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

const fn event_type_name(value: ExtensionTelemetryEventType) -> &'static str {
    match value {
        ExtensionTelemetryEventType::InvocationStarted => "invocation_started",
        ExtensionTelemetryEventType::CapabilityRequested => "capability_requested",
        ExtensionTelemetryEventType::CapabilityAdmitted => "capability_admitted",
        ExtensionTelemetryEventType::CapabilityDenied => "capability_denied",
        ExtensionTelemetryEventType::ExternalCallStarted => "external_call_started",
        ExtensionTelemetryEventType::ExternalCallCompleted => "external_call_completed",
        ExtensionTelemetryEventType::ArtifactProduced => "artifact_produced",
        ExtensionTelemetryEventType::InvocationSuspended => "invocation_suspended",
        ExtensionTelemetryEventType::InvocationResumed => "invocation_resumed",
        ExtensionTelemetryEventType::InvocationCancelled => "invocation_cancelled",
        ExtensionTelemetryEventType::InvocationCompleted => "invocation_completed",
        ExtensionTelemetryEventType::InvocationFailed => "invocation_failed",
        ExtensionTelemetryEventType::VerificationCompleted => "verification_completed",
    }
}

const fn routing_mode_name(value: ExtensionRoutingMode) -> &'static str {
    match value {
        ExtensionRoutingMode::Model => "model",
        ExtensionRoutingMode::Tool => "tool",
        ExtensionRoutingMode::Retrieval => "retrieval",
        ExtensionRoutingMode::FineTune => "fine_tune",
        ExtensionRoutingMode::TestTimeCompute => "test_time_compute",
        ExtensionRoutingMode::Workflow => "workflow",
        ExtensionRoutingMode::Hybrid => "hybrid",
    }
}

const fn terminal_status_name(value: ExtensionTerminalStatus) -> &'static str {
    match value {
        ExtensionTerminalStatus::NonTerminal => "non_terminal",
        ExtensionTerminalStatus::Succeeded => "succeeded",
        ExtensionTerminalStatus::Failed => "failed",
        ExtensionTerminalStatus::Cancelled => "cancelled",
        ExtensionTerminalStatus::ReconciliationRequired => "reconciliation_required",
    }
}

const fn verifier_status_name(value: ExtensionVerifierStatus) -> &'static str {
    match value {
        ExtensionVerifierStatus::NotRun => "not_run",
        ExtensionVerifierStatus::Pending => "pending",
        ExtensionVerifierStatus::Passed => "passed",
        ExtensionVerifierStatus::Failed => "failed",
        ExtensionVerifierStatus::Inconclusive => "inconclusive",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_api_contract::extension::{
        CapabilityGrant, EXTENSION_TELEMETRY_SCHEMA, EXTENSION_TOKEN_SCHEMA, ExtensionResourceScope,
    };

    fn token(context: CapabilityTokenContext) -> CapabilityToken {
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
                capability: "crm.customer.read".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![ExtensionResourceScope::Invocation],
            }],
            audience: "acme.salesforce".into(),
            issued_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            generation_epoch: 3,
            delegable: false,
        }
    }

    fn telemetry(context: CapabilityTokenContext) -> ExtensionTelemetry {
        ExtensionTelemetry {
            schema: EXTENSION_TELEMETRY_SCHEMA.into(),
            event_id: Uuid::new_v4(),
            company_id: context.company_id,
            task_id: context.task_id,
            run_id: context.run_id.unwrap(),
            invocation_id: Uuid::new_v4(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            sequence: 1,
            attempt: 1,
            event_type: ExtensionTelemetryEventType::InvocationStarted,
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            routing_mode: ExtensionRoutingMode::Tool,
            occurred_at: Utc::now(),
            latency_micros: 0,
            cost_microunits: 0,
            retry_count: 0,
            human_intervention_count: 0,
            terminal_status: ExtensionTerminalStatus::NonTerminal,
            quality_millis: None,
            verifier_status: ExtensionVerifierStatus::NotRun,
            failure_code: None,
            context_digest: format!("sha256:{}", "a".repeat(64)),
            trajectory_digest: format!("sha256:{}", "b".repeat(64)),
            correction_digest: None,
            verifier_evidence_digest: None,
        }
    }

    #[test]
    fn telemetry_scope_requires_exact_run_extension_capability_and_effect() {
        let context = CapabilityTokenContext {
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            run_id: Some(Uuid::new_v4()),
        };
        let token = token(context);
        let telemetry = telemetry(context);
        validate_scope(context, &token, &telemetry).expect("exact scope is admitted");

        assert!(
            validate_scope(
                context,
                &token,
                &ExtensionTelemetry {
                    run_id: Uuid::new_v4(),
                    ..telemetry.clone()
                }
            )
            .is_err()
        );
        assert!(
            validate_scope(
                context,
                &token,
                &ExtensionTelemetry {
                    effect: EffectClass::ExternalMutation,
                    ..telemetry
                }
            )
            .is_err()
        );
    }
}
