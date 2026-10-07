//! Production Task 16 → Task 17 extension hostcall boundary.
//!
//! This first vertical lane implements typed ToolRegistry requests. Admission
//! rechecks company-scoped trust, generation, run ownership, kill switches,
//! explicit generic + tool-specific grants, and a durable run quota before
//! the registry can observe the request. An authored admission receipt is
//! committed before the effect; arguments are represented only by a digest.

use chrono::Utc;
use hsm_api_contract::extension::{CapabilityToken, ExtensionEffect, ExtensionResourceScope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use sqlx::types::Json as SqlxJson;
use std::collections::HashMap;
use uuid::Uuid;

use super::extension_host::{CapabilityRequest, HostPolicy, admit_request, cap_response};
use crate::tools::{ToolCall, ToolRegistry};

const TOOL_CAPABILITY: &str = "tool:invoke";
const EXEC_CAPABILITY: &str = "exec:sandbox";
const HTTP_CAPABILITY: &str = "http:request";
const SESSION_CAPABILITY: &str = "session:read";
const UI_CAPABILITY: &str = "ui:prompt";
const SURFACE_PUBLISH_CAPABILITY: &str = "ui:surface:publish";
const EVENT_CAPABILITY: &str = "event:bus";
const SANDBOX_TOOL_NAME: &str = "company_sandbox_exec";
// The agent bash sandbox's digest-pinned image: a tag moves under the host
// without review, so the same extension grant would run new code.
const EXTENSION_SANDBOX_IMAGE: &str = crate::harness::PINNED_ALPINE_IMAGE;
const EXTENSION_SANDBOX_TIMEOUT_MS: u64 = 30_000;
const EXTENSION_SANDBOX_MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub enum ExtensionDispatchError {
    Db(sqlx::Error),
    Artifact(super::extension_artifacts::ExtensionArtifactError),
    Effect(super::extension_effects::ExtensionEffectError),
    Policy(super::extension_policy::ExtensionPolicyProjectionError),
    State(super::extension_state::ExtensionStateError),
    Refused(String),
    Unsupported(String),
    Cancelled(String),
    CompletionReceiptFailed(sqlx::Error),
}

impl std::fmt::Display for ExtensionDispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(f, "extension dispatch database error: {error}"),
            Self::Artifact(error) => write!(f, "extension artifact dispatch failed: {error}"),
            Self::Effect(error) => write!(f, "extension effect dispatch failed: {error}"),
            Self::Policy(error) => write!(f, "extension policy dispatch failed: {error}"),
            Self::State(error) => write!(f, "extension state dispatch failed: {error}"),
            Self::Refused(reason) => write!(f, "extension dispatch refused: {reason}"),
            Self::Unsupported(capability) => {
                write!(
                    f,
                    "extension capability `{capability}` is not production-wired"
                )
            }
            Self::Cancelled(reason) => write!(f, "extension invocation cancelled: {reason}"),
            Self::CompletionReceiptFailed(error) => write!(
                f,
                "extension effect completed but its completion receipt failed: {error}"
            ),
        }
    }
}

impl std::error::Error for ExtensionDispatchError {}

impl From<sqlx::Error> for ExtensionDispatchError {
    fn from(error: sqlx::Error) -> Self {
        Self::Db(error)
    }
}

impl From<super::extension_artifacts::ExtensionArtifactError> for ExtensionDispatchError {
    fn from(error: super::extension_artifacts::ExtensionArtifactError) -> Self {
        match error {
            super::extension_artifacts::ExtensionArtifactError::Db(error) => Self::Db(error),
            other => Self::Artifact(other),
        }
    }
}

impl From<super::extension_effects::ExtensionEffectError> for ExtensionDispatchError {
    fn from(error: super::extension_effects::ExtensionEffectError) -> Self {
        match error {
            super::extension_effects::ExtensionEffectError::Db(error) => Self::Db(error),
            other => Self::Effect(other),
        }
    }
}

impl From<super::extension_policy::ExtensionPolicyProjectionError> for ExtensionDispatchError {
    fn from(error: super::extension_policy::ExtensionPolicyProjectionError) -> Self {
        match error {
            super::extension_policy::ExtensionPolicyProjectionError::Db(error) => Self::Db(error),
            super::extension_policy::ExtensionPolicyProjectionError::ApprovalRequired(required) => {
                Self::Policy(
                    super::extension_policy::ExtensionPolicyProjectionError::ApprovalRequired(
                        required,
                    ),
                )
            }
            other => Self::Policy(other),
        }
    }
}

impl From<super::extension_state::ExtensionStateError> for ExtensionDispatchError {
    fn from(error: super::extension_state::ExtensionStateError) -> Self {
        match error {
            super::extension_state::ExtensionStateError::Db(error) => Self::Db(error),
            other => Self::State(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionToolDispatch {
    pub success: bool,
    pub response: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionHttpDispatch {
    pub status: u16,
    pub response: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionGovernanceDispatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<hsm_api_contract::surface::SurfaceDocument>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSessionDispatch {
    pub response: String,
    pub truncated: bool,
}

/// Recheck the immutable host authority shared by lifecycle and effect
/// dispatch. This remains scoped to Company OS adapters so callers cannot use
/// successful identity verification as a substitute for a capability/resource
/// check.
pub(super) async fn authorize_token_identity_for_host(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    token: &CapabilityToken,
) -> Result<(), ExtensionDispatchError> {
    if token.generation_epoch != generation_epoch
        || token.run_id != context.run_id
        || context.run_id != Some(run_id)
    {
        return Err(ExtensionDispatchError::Refused(
            "capability token does not match the host generation/run context".into(),
        ));
    }
    let row_matches: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_extensions WHERE id=$1 AND company_id=$2 AND extension_id=$3 AND version=$4)",
    )
    .bind(extension_row_id)
    .bind(context.company_id)
    .bind(&token.extension_id)
    .bind(&token.extension_version)
    .fetch_one(pool)
    .await?;
    if !row_matches {
        return Err(ExtensionDispatchError::Refused(
            "capability token extension identity does not match the dispatch row".into(),
        ));
    }
    super::extension_trust::verify_capability_token(pool, context, token, Utc::now())
        .await
        .map_err(|error| ExtensionDispatchError::Refused(error.to_string()))
}

/// Token-aware admission used by every transport adapter before it delegates
/// to one of the private typed dispatch helpers below. The existing durable
/// quota/trust checks remain in those helpers; this check adds the
/// server-minted universal-token and exact-resource binding at the outer host
/// boundary.
async fn authorize_token_for_host(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    token: &CapabilityToken,
    required_capability: &str,
    resource: &ExtensionResourceScope,
) -> Result<(), ExtensionDispatchError> {
    resource
        .validate()
        .map_err(|error| ExtensionDispatchError::Refused(error.to_string()))?;
    if !token.grants_resource(required_capability, resource) {
        return Err(ExtensionDispatchError::Refused(format!(
            "capability token does not grant `{required_capability}` for the requested resource"
        )));
    }
    authorize_token_identity_for_host(
        pool,
        context,
        extension_row_id,
        generation_epoch,
        run_id,
        token,
    )
    .await
}

async fn wait_for_invocation_revocation(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
) -> Result<String, sqlx::Error> {
    loop {
        let revoked: bool = sqlx::query_scalar(
            r#"SELECT NOT EXISTS (
                   SELECT 1
                   FROM company_extensions ce
                   JOIN agent_runs ar ON ar.id=$4 AND ar.company_id=$1 AND ar.status='running'
                   WHERE ce.id=$2 AND ce.company_id=$1 AND ce.status='trusted'
                     AND ce.generation_epoch=$3
                     AND NOT EXISTS (
                         SELECT 1 FROM company_extension_kill_switches ks
                         WHERE ks.active=TRUE AND (
                               ks.scope='global'
                            OR (ks.scope='company' AND ks.company_id=$1)
                            OR (ks.scope='extension' AND ks.company_id=$1 AND ks.extension_id=ce.extension_id)
                            OR (ks.scope='version' AND ks.company_id=$1 AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                            OR (ks.scope='run' AND ks.company_id=$1 AND ks.run_id=$4)
                         )
                     )
               )"#,
        )
        .bind(company_id)
        .bind(extension_row_id)
        .bind(generation_epoch)
        .bind(run_id)
        .fetch_one(pool)
        .await?;
        if revoked {
            return Ok("trust, generation, run state, or kill-switch authority changed".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// Configure the durable invocation budget for one trusted extension run.
/// Reconfiguration is explicit and replaces the remaining budget; callers
/// must therefore keep this function behind the operator policy boundary.
#[cfg(test)]
pub(super) async fn configure_run_capability_quota(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    capability: &str,
    limit: u64,
) -> Result<(), ExtensionDispatchError> {
    if !matches!(
        capability,
        TOOL_CAPABILITY
            | EXEC_CAPABILITY
            | HTTP_CAPABILITY
            | SESSION_CAPABILITY
            | UI_CAPABILITY
            | SURFACE_PUBLISH_CAPABILITY
            | EVENT_CAPABILITY
    ) {
        return Err(ExtensionDispatchError::Unsupported(capability.to_string()));
    }
    let limit = i64::try_from(limit)
        .map_err(|_| ExtensionDispatchError::Refused("quota exceeds i64".into()))?;
    let configured = sqlx::query(
        r#"INSERT INTO company_extension_host_run_quotas
               (company_id, extension_row_id, generation_epoch, run_id, capability,
                configured_limit, remaining)
           SELECT $1, ce.id, ce.generation_epoch, ar.id, $5, $6, $6
           FROM company_extensions ce
           JOIN agent_runs ar ON ar.id=$4 AND ar.company_id=$1 AND ar.status='running'
           WHERE ce.id=$2 AND ce.company_id=$1 AND ce.status='trusted'
             AND ce.generation_epoch=$3
             AND ce.granted_capabilities ? $5
             AND NOT EXISTS (
                 SELECT 1 FROM company_extension_kill_switches ks
                 WHERE ks.active=TRUE AND (
                       ks.scope='global'
                    OR (ks.scope='company' AND ks.company_id=$1)
                    OR (ks.scope='extension' AND ks.company_id=$1 AND ks.extension_id=ce.extension_id)
                    OR (ks.scope='version' AND ks.company_id=$1 AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                    OR (ks.scope='run' AND ks.company_id=$1 AND ks.run_id=$4)
                 )
             )
           ON CONFLICT (company_id, extension_row_id, generation_epoch, run_id, capability)
           DO UPDATE SET configured_limit=EXCLUDED.configured_limit,
                         remaining=EXCLUDED.remaining,
                         updated_at=now()"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(generation_epoch)
    .bind(run_id)
    .bind(capability)
    .bind(limit)
    .execute(pool)
    .await?;
    if configured.rows_affected() != 1 {
        return Err(ExtensionDispatchError::Refused(
            "quota requires a current trusted extension, active company run, explicit grant, and no kill switch"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) async fn configure_run_tool_quota(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    limit: u64,
) -> Result<(), ExtensionDispatchError> {
    configure_run_capability_quota(
        pool,
        company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        TOOL_CAPABILITY,
        limit,
    )
    .await
}

#[cfg(test)]
pub(super) async fn configure_run_exec_quota(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    limit: u64,
) -> Result<(), ExtensionDispatchError> {
    configure_run_capability_quota(
        pool,
        company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        EXEC_CAPABILITY,
        limit,
    )
    .await
}

/// Dispatch one typed extension Tool request through the canonical registry.
async fn dispatch_tool_request(
    pool: &PgPool,
    registry: &mut ToolRegistry,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    request: CapabilityRequest,
) -> Result<ExtensionToolDispatch, ExtensionDispatchError> {
    let CapabilityRequest::Tool {
        tool_name,
        arguments,
    } = request
    else {
        return Err(ExtensionDispatchError::Unsupported(
            request.required_grant().to_string(),
        ));
    };
    let request = CapabilityRequest::Tool {
        tool_name: tool_name.clone(),
        arguments: arguments.clone(),
    };
    let tool_grant = format!("tool:{tool_name}");
    let arguments_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&arguments).map_err(|error| {
            ExtensionDispatchError::Refused(format!("tool arguments are not serializable: {error}"))
        })?)
    );

    // Atomic admission: consume exactly one durable quota only while all
    // current trust, identity, run, per-tool grant, and kill-switch predicates
    // still hold. This is the final database check before ToolRegistry.
    let mut tx = pool.begin().await?;
    let grants: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"UPDATE company_extension_host_run_quotas q
           SET remaining=remaining-1, updated_at=now()
           FROM company_extensions ce, agent_runs ar
           WHERE q.company_id=$1 AND q.extension_row_id=$2
             AND q.generation_epoch=$3 AND q.run_id=$4 AND q.capability=$5
             AND q.remaining>0
             AND ce.id=q.extension_row_id AND ce.company_id=q.company_id
             AND ce.status='trusted' AND ce.generation_epoch=q.generation_epoch
             AND ce.granted_capabilities ? $5
             AND ce.granted_capabilities ? $6
             AND ar.id=q.run_id AND ar.company_id=q.company_id AND ar.status='running'
             AND NOT EXISTS (
                 SELECT 1 FROM company_extension_kill_switches ks
                 WHERE ks.active=TRUE AND (
                       ks.scope='global'
                    OR (ks.scope='company' AND ks.company_id=q.company_id)
                    OR (ks.scope='extension' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id)
                    OR (ks.scope='version' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                    OR (ks.scope='run' AND ks.company_id=q.company_id AND ks.run_id=q.run_id)
                 )
             )
           RETURNING ce.granted_capabilities"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(generation_epoch)
    .bind(run_id)
    .bind(TOOL_CAPABILITY)
    .bind(&tool_grant)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(grants) = grants else {
        tx.rollback().await?;
        return Err(ExtensionDispatchError::Refused(
            "trust, generation, run, grant, kill-switch, or quota admission failed".into(),
        ));
    };
    let grants = grants
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut policy = HostPolicy::new(grants, HashMap::from([(TOOL_CAPABILITY.to_string(), 1)]));
    admit_request(&mut policy, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;
    let invocation_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_admitted',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": TOOL_CAPABILITY,
        "tool_name": tool_name,
        "arguments_sha256": arguments_digest,
        "arguments_excluded": true,
    }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut execution = Box::pin(registry.execute(ToolCall {
        name: tool_name.clone(),
        parameters: arguments,
        call_id: invocation_id.to_string(),
        idempotency_key: Some(format!("extension:{invocation_id}")),
        harness_run: None,
    }));
    let revocation = wait_for_invocation_revocation(
        pool,
        company_id,
        extension_row_id,
        generation_epoch,
        run_id,
    );
    tokio::pin!(revocation);
    let result = tokio::select! {
        result = &mut execution => result,
        revoked = &mut revocation => {
            let reason = revoked.map_err(ExtensionDispatchError::Db)?;
            // Dropping the registry future is the cancellation boundary. The
            // registry and its subprocess providers are required to own and
            // clean up their descendants on future cancellation.
            drop(execution);
            sqlx::query(
                r#"INSERT INTO governance_events
                       (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
                   VALUES ($1, 'extension_host', 'authored_extension_host_cancelled',
                           'company_extension', $2, $3, 'warning', 'system')"#,
            )
            .bind(company_id)
            .bind(extension_row_id.to_string())
            .bind(json!({
                "schema": "company_os.extension_host_receipt.v1",
                "invocation_id": invocation_id,
                "run_id": run_id,
                "generation_epoch": generation_epoch,
                "capability": TOOL_CAPABILITY,
                "tool_name": tool_name,
                "reason": reason,
                "arguments_excluded": true,
                "response_excluded": true,
            }))
            .execute(pool)
            .await?;
            return Err(ExtensionDispatchError::Cancelled(reason));
        }
    };
    let raw_response = if result.output.success {
        result.output.result.clone()
    } else {
        result
            .output
            .error
            .clone()
            .unwrap_or_else(|| "tool failed".to_string())
    };
    let (response, truncated) = cap_response(&policy, &raw_response);
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_completed',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": TOOL_CAPABILITY,
        "tool_name": tool_name,
        "success": result.output.success,
        "response_bytes": raw_response.len(),
        "response_truncated": truncated,
        "response_excluded": true,
    }))
    .execute(pool)
    .await
    .map_err(ExtensionDispatchError::CompletionReceiptFailed)?;

    Ok(ExtensionToolDispatch {
        success: result.output.success,
        response,
        truncated,
    })
}

/// Token-aware ToolRegistry dispatch. New transports should call this
/// wrapper; the older function remains for existing in-process test/compatibility
/// callers while the migration to universal invocation envelopes proceeds.
pub async fn dispatch_tool_request_with_token(
    pool: &PgPool,
    registry: &mut ToolRegistry,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    token: &CapabilityToken,
    request: CapabilityRequest,
) -> Result<ExtensionToolDispatch, ExtensionDispatchError> {
    let required = match &request {
        CapabilityRequest::Tool { tool_name, .. } => format!("tool:{tool_name}"),
        _ => request.required_grant().to_string(),
    };
    let resource = match &request {
        CapabilityRequest::Tool { tool_name, .. } => ExtensionResourceScope::Exact {
            resource_type: "tool".into(),
            resource_id: tool_name.clone(),
        },
        _ => ExtensionResourceScope::Invocation,
    };
    authorize_token_for_host(
        pool,
        context,
        extension_row_id,
        generation_epoch,
        run_id,
        token,
        &required,
        &resource,
    )
    .await?;
    dispatch_tool_request(
        pool,
        registry,
        context.company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        request,
    )
    .await
}

/// Dispatch one typed extension Exec request through the canonical sandbox
/// ToolRegistry provider. The host owns the image, environment, network,
/// filesystem mode, timeout, and output bound; extensions supply argv only.
async fn dispatch_exec_request(
    pool: &PgPool,
    registry: &mut ToolRegistry,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    request: CapabilityRequest,
) -> Result<ExtensionToolDispatch, ExtensionDispatchError> {
    let CapabilityRequest::Exec { argv } = request else {
        return Err(ExtensionDispatchError::Unsupported(
            request.required_grant().to_string(),
        ));
    };
    let request = CapabilityRequest::Exec { argv: argv.clone() };

    // Reject empty argv and shell interpreters before durable quota admission.
    let mut mediation_policy = HostPolicy::new(
        vec![EXEC_CAPABILITY.to_string()],
        HashMap::from([(EXEC_CAPABILITY.to_string(), 1)]),
    );
    admit_request(&mut mediation_policy, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;

    let program_grant = format!("exec:program:{}", argv[0]);
    let argv_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&argv).map_err(|error| {
            ExtensionDispatchError::Refused(format!("exec argv is not serializable: {error}"))
        })?)
    );
    let program_digest = format!("{:x}", Sha256::digest(argv[0].as_bytes()));

    let mut tx = pool.begin().await?;
    let grants: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"UPDATE company_extension_host_run_quotas q
           SET remaining=remaining-1, updated_at=now()
           FROM company_extensions ce, agent_runs ar
           WHERE q.company_id=$1 AND q.extension_row_id=$2
             AND q.generation_epoch=$3 AND q.run_id=$4 AND q.capability=$5
             AND q.remaining>0
             AND ce.id=q.extension_row_id AND ce.company_id=q.company_id
             AND ce.status='trusted' AND ce.generation_epoch=q.generation_epoch
             AND ce.granted_capabilities ? $5
             AND ce.granted_capabilities ? $6
             AND ar.id=q.run_id AND ar.company_id=q.company_id AND ar.status='running'
             AND NOT EXISTS (
                 SELECT 1 FROM company_extension_kill_switches ks
                 WHERE ks.active=TRUE AND (
                       ks.scope='global'
                    OR (ks.scope='company' AND ks.company_id=q.company_id)
                    OR (ks.scope='extension' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id)
                    OR (ks.scope='version' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                    OR (ks.scope='run' AND ks.company_id=q.company_id AND ks.run_id=q.run_id)
                 )
             )
           RETURNING ce.granted_capabilities"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(generation_epoch)
    .bind(run_id)
    .bind(EXEC_CAPABILITY)
    .bind(&program_grant)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(grants) = grants else {
        tx.rollback().await?;
        return Err(ExtensionDispatchError::Refused(
            "trust, generation, run, executable grant, kill-switch, or Exec quota admission failed"
                .into(),
        ));
    };
    let grants = grants
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut policy = HostPolicy::new(grants, HashMap::from([(EXEC_CAPABILITY.to_string(), 1)]));
    admit_request(&mut policy, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;

    let invocation_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_admitted',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": EXEC_CAPABILITY,
        "sandbox_tool": SANDBOX_TOOL_NAME,
        "program_sha256": program_digest,
        "argv_sha256": argv_digest,
        "argv_excluded": true,
    }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let parameters = json!({
        "image": EXTENSION_SANDBOX_IMAGE,
        "argv": argv,
        "network": false,
        "read_only": true,
        "timeout_ms": EXTENSION_SANDBOX_TIMEOUT_MS,
        "max_output_bytes": EXTENSION_SANDBOX_MAX_OUTPUT_BYTES,
    });
    let mut execution = Box::pin(registry.execute(ToolCall {
        name: SANDBOX_TOOL_NAME.to_string(),
        parameters,
        call_id: invocation_id.to_string(),
        idempotency_key: Some(format!("extension:{invocation_id}")),
        harness_run: None,
    }));
    let revocation = wait_for_invocation_revocation(
        pool,
        company_id,
        extension_row_id,
        generation_epoch,
        run_id,
    );
    tokio::pin!(revocation);
    let result = tokio::select! {
        result = &mut execution => result,
        revoked = &mut revocation => {
            let reason = revoked.map_err(ExtensionDispatchError::Db)?;
            drop(execution);
            sqlx::query(
                r#"INSERT INTO governance_events
                       (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
                   VALUES ($1, 'extension_host', 'authored_extension_host_cancelled',
                           'company_extension', $2, $3, 'warning', 'system')"#,
            )
            .bind(company_id)
            .bind(extension_row_id.to_string())
            .bind(json!({
                "schema": "company_os.extension_host_receipt.v1",
                "invocation_id": invocation_id,
                "run_id": run_id,
                "generation_epoch": generation_epoch,
                "capability": EXEC_CAPABILITY,
                "sandbox_tool": SANDBOX_TOOL_NAME,
                "reason": reason,
                "argv_excluded": true,
                "response_excluded": true,
            }))
            .execute(pool)
            .await?;
            return Err(ExtensionDispatchError::Cancelled(reason));
        }
    };
    let raw_response = if result.output.success {
        result.output.result.clone()
    } else {
        result
            .output
            .error
            .clone()
            .unwrap_or_else(|| "sandboxed Exec failed".to_string())
    };
    let (response, truncated) = cap_response(&policy, &raw_response);
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_completed',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": EXEC_CAPABILITY,
        "sandbox_tool": SANDBOX_TOOL_NAME,
        "success": result.output.success,
        "response_bytes": raw_response.len(),
        "response_truncated": truncated,
        "response_excluded": true,
    }))
    .execute(pool)
    .await
    .map_err(ExtensionDispatchError::CompletionReceiptFailed)?;

    Ok(ExtensionToolDispatch {
        success: result.output.success,
        response,
        truncated,
    })
}

/// Read the active dialogue branch for the host-owned session. Extensions may
/// choose only the bounded window size; they cannot name or traverse sessions.
async fn dispatch_session_request(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    host_session_id: &str,
    request: CapabilityRequest,
) -> Result<ExtensionSessionDispatch, ExtensionDispatchError> {
    let CapabilityRequest::Session { recent_turns } = request else {
        return Err(ExtensionDispatchError::Unsupported(
            request.required_grant().to_string(),
        ));
    };
    let request = CapabilityRequest::Session { recent_turns };
    if super::dialogue_api::safe_session_id(host_session_id).is_none() {
        return Err(ExtensionDispatchError::Refused(
            "host dialogue session id is invalid".into(),
        ));
    }
    let mut mediation = HostPolicy::new(
        vec![SESSION_CAPABILITY.to_string()],
        HashMap::from([(SESSION_CAPABILITY.to_string(), 1)]),
    );
    admit_request(&mut mediation, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;
    let session_digest = format!("{:x}", Sha256::digest(host_session_id.as_bytes()));

    let mut tx = pool.begin().await?;
    let grants: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"UPDATE company_extension_host_run_quotas q
           SET remaining=remaining-1, updated_at=now()
           FROM company_extensions ce, agent_runs ar
           WHERE q.company_id=$1 AND q.extension_row_id=$2
             AND q.generation_epoch=$3 AND q.run_id=$4 AND q.capability=$5
             AND q.remaining>0
             AND ce.id=q.extension_row_id AND ce.company_id=q.company_id
             AND ce.status='trusted' AND ce.generation_epoch=q.generation_epoch
             AND ce.granted_capabilities ? $5
             AND ar.id=q.run_id AND ar.company_id=q.company_id AND ar.status='running'
             AND NOT EXISTS (
                 SELECT 1 FROM company_extension_kill_switches ks
                 WHERE ks.active=TRUE AND (
                       ks.scope='global'
                    OR (ks.scope='company' AND ks.company_id=q.company_id)
                    OR (ks.scope='extension' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id)
                    OR (ks.scope='version' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                    OR (ks.scope='run' AND ks.company_id=q.company_id AND ks.run_id=q.run_id)
                 )
             )
           RETURNING ce.granted_capabilities"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(generation_epoch)
    .bind(run_id)
    .bind(SESSION_CAPABILITY)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(grants) = grants else {
        tx.rollback().await?;
        return Err(ExtensionDispatchError::Refused(
            "trust, generation, run, session grant, kill-switch, or quota admission failed".into(),
        ));
    };
    let grants = grants
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut policy = HostPolicy::new(grants, HashMap::from([(SESSION_CAPABILITY.to_string(), 1)]));
    admit_request(&mut policy, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;

    let invocation_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_admitted',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": SESSION_CAPABILITY,
        "session_sha256": session_digest,
        "recent_turns": recent_turns,
        "content_excluded": true,
    }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let window = match super::dialogue_api::read_extension_session_window(
        pool,
        company_id,
        host_session_id,
        recent_turns,
    )
    .await
    {
        Ok(window) => window,
        Err(reason) => {
            sqlx::query(
                r#"INSERT INTO governance_events
                       (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
                   VALUES ($1, 'extension_host', 'authored_extension_host_failed',
                           'company_extension', $2, $3, 'warning', 'system')"#,
            )
            .bind(company_id)
            .bind(extension_row_id.to_string())
            .bind(json!({
                "schema": "company_os.extension_host_receipt.v1",
                "invocation_id": invocation_id,
                "run_id": run_id,
                "generation_epoch": generation_epoch,
                "capability": SESSION_CAPABILITY,
                "reason": "dialogue session unavailable",
                "content_excluded": true,
            }))
            .execute(pool)
            .await?;
            return Err(ExtensionDispatchError::Refused(reason));
        }
    };
    let raw_response = serde_json::to_string(&window).map_err(|error| {
        ExtensionDispatchError::Refused(format!("dialogue window is not serializable: {error}"))
    })?;
    let (response, truncated) = cap_response(&policy, &raw_response);
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_completed',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": SESSION_CAPABILITY,
        "response_bytes": raw_response.len(),
        "response_truncated": truncated,
        "content_excluded": true,
    }))
    .execute(pool)
    .await
    .map_err(ExtensionDispatchError::CompletionReceiptFailed)?;

    Ok(ExtensionSessionDispatch {
        response,
        truncated,
    })
}

/// Surface a typed UI prompt or event on the existing company governance
/// workflow feed. Admission, the surfaced event, and completion commit in one
/// transaction, so notifications cannot escape without durable authority.
async fn dispatch_governance_request(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    request: CapabilityRequest,
) -> Result<ExtensionGovernanceDispatch, ExtensionDispatchError> {
    let (capability, surfaced_action, content_digest, surfaced_payload) = match &request {
        CapabilityRequest::Ui { message } => {
            let mut mediation = HostPolicy::new(
                vec![UI_CAPABILITY.to_string()],
                HashMap::from([(UI_CAPABILITY.to_string(), 1)]),
            );
            admit_request(&mut mediation, &request)
                .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;
            (
                UI_CAPABILITY,
                "authored_extension_ui_prompt",
                format!("{:x}", Sha256::digest(message.as_bytes())),
                json!({
                    "schema": "company_os.extension_ui_prompt.v1",
                    "message": super::work_package_governance::redact_secret_text(message),
                }),
            )
        }
        CapabilityRequest::Event { topic } => {
            let mut mediation = HostPolicy::new(
                vec![EVENT_CAPABILITY.to_string()],
                HashMap::from([(EVENT_CAPABILITY.to_string(), 1)]),
            );
            admit_request(&mut mediation, &request)
                .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;
            (
                EVENT_CAPABILITY,
                "authored_extension_event",
                format!("{:x}", Sha256::digest(topic.as_bytes())),
                json!({
                    "schema": "company_os.extension_event.v1",
                    "topic": topic,
                }),
            )
        }
        CapabilityRequest::SurfacePublish {
            idempotency_key,
            content,
        } => {
            if idempotency_key.trim().is_empty()
                || idempotency_key.len() > 128
                || idempotency_key.chars().any(char::is_control)
            {
                return Err(ExtensionDispatchError::Refused(
                    "extension Surface idempotencyKey is invalid".into(),
                ));
            }
            content
                .validate()
                .map_err(ExtensionDispatchError::Refused)?;
            if content.run_id != Some(run_id) {
                return Err(ExtensionDispatchError::Refused(
                    "extension Surface must link to its authenticated run".into(),
                ));
            }
            let encoded = serde_json::to_vec(&(run_id, content)).map_err(|error| {
                ExtensionDispatchError::Refused(format!(
                    "extension Surface cannot be serialized: {error}"
                ))
            })?;
            (
                SURFACE_PUBLISH_CAPABILITY,
                "published_extension_surface",
                format!("{:x}", Sha256::digest(encoded)),
                json!({
                    "schema": "company_os.extension_surface_publish.v1",
                    "surface_kind": content.kind,
                    "content_sha256": format!("{:x}", Sha256::digest(
                        serde_json::to_vec(content).map_err(|error| ExtensionDispatchError::Refused(error.to_string()))?
                    )),
                }),
            )
        }
        _ => {
            return Err(ExtensionDispatchError::Unsupported(
                request.required_grant().to_string(),
            ));
        }
    };

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let mut extension_surface_identity: Option<(String, String)> = None;
    let mut extension_surface_actor: Option<String> = None;
    if let CapabilityRequest::SurfacePublish {
        idempotency_key,
        content,
    } = &request
    {
        let identity: Option<(String, String, SqlxJson<Value>)> = sqlx::query_as(
            "SELECT extension_id,version,manifest FROM company_extensions WHERE company_id=$1 AND id=$2 AND status='trusted' AND generation_epoch=$3",
        )
        .bind(company_id)
        .bind(extension_row_id)
        .bind(generation_epoch)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((extension_id, version, manifest)) = identity else {
            return Err(ExtensionDispatchError::Refused(
                "extension trust or generation changed before Surface publication".into(),
            ));
        };
        if !manifest_declares_surface(&manifest.0, content) {
            return Err(ExtensionDispatchError::Refused(
                "Surface kind and schema are not declared by the admitted extension manifest"
                    .into(),
            ));
        }
        let actor = format!("extension:{extension_row_id}");
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 731905))")
            .bind(company_id.to_string())
            .execute(&mut *tx)
            .await?;
        if let Some(surface) = super::surfaces::replay_extension_surface_tx(
            &mut tx,
            company_id,
            &actor,
            idempotency_key,
            &content_digest,
        )
        .await
        .map_err(ExtensionDispatchError::Refused)?
        {
            tx.commit().await?;
            return Ok(ExtensionGovernanceDispatch {
                event_id: None,
                surface: Some(surface),
            });
        }
        extension_surface_identity = Some((extension_id, version));
        extension_surface_actor = Some(actor);
    }
    let grants: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"UPDATE company_extension_host_run_quotas q
           SET remaining=remaining-1, updated_at=now()
           FROM company_extensions ce, agent_runs ar
           WHERE q.company_id=$1 AND q.extension_row_id=$2
             AND q.generation_epoch=$3 AND q.run_id=$4 AND q.capability=$5
             AND q.remaining>0
             AND ce.id=q.extension_row_id AND ce.company_id=q.company_id
             AND ce.status='trusted' AND ce.generation_epoch=q.generation_epoch
             AND ce.granted_capabilities ? $5
             AND ar.id=q.run_id AND ar.company_id=q.company_id AND ar.status='running'
             AND NOT EXISTS (
                 SELECT 1 FROM company_extension_kill_switches ks
                 WHERE ks.active=TRUE AND (
                       ks.scope='global'
                    OR (ks.scope='company' AND ks.company_id=q.company_id)
                    OR (ks.scope='extension' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id)
                    OR (ks.scope='version' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                    OR (ks.scope='run' AND ks.company_id=q.company_id AND ks.run_id=q.run_id)
                 )
             )
           RETURNING ce.granted_capabilities"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(generation_epoch)
    .bind(run_id)
    .bind(capability)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(grants) = grants else {
        tx.rollback().await?;
        return Err(ExtensionDispatchError::Refused(
            "trust, generation, run, grant, kill-switch, or governance quota admission failed"
                .into(),
        ));
    };
    let grants = grants
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut policy = HostPolicy::new(grants, HashMap::from([(capability.to_string(), 1)]));
    admit_request(&mut policy, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;

    let published_surface = if let CapabilityRequest::SurfacePublish {
        idempotency_key,
        content,
    } = &request
    {
        let (extension_id, version) = extension_surface_identity
            .as_ref()
            .expect("Surface identity was resolved before capability admission");
        let source_id = format!("{extension_id}@{version}");
        Some(
            super::surfaces::create_extension_surface_tx(
                &mut tx,
                company_id,
                &source_id,
                run_id,
                extension_surface_actor
                    .as_deref()
                    .expect("Surface actor was resolved before capability admission"),
                idempotency_key,
                &content_digest,
                content,
            )
            .await
            .map_err(ExtensionDispatchError::Refused)?,
        )
    } else {
        None
    };

    let invocation_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_admitted',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": capability,
        "content_sha256": content_digest,
        "content_excluded": true,
    }))
    .execute(&mut *tx)
    .await?;

    let mut surfaced_payload = surfaced_payload;
    if let Some(payload) = surfaced_payload.as_object_mut() {
        payload.insert("invocation_id".into(), json!(invocation_id));
        payload.insert("run_id".into(), json!(run_id));
        payload.insert("generation_epoch".into(), json!(generation_epoch));
        payload.insert("extension_row_id".into(), json!(extension_row_id));
        if let Some(surface) = &published_surface {
            payload.insert("surface_id".into(), json!(surface.id));
            payload.insert("surface_revision".into(), json!(surface.revision));
        }
    }
    let event_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', $2, 'company_extension', $3, $4, 'info', 'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(surfaced_action)
    .bind(extension_row_id.to_string())
    .bind(surfaced_payload)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_completed',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": capability,
        "event_id": event_id,
        "content_excluded": true,
    }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(ExtensionGovernanceDispatch {
        event_id: Some(event_id),
        surface: published_surface,
    })
}

fn manifest_declares_surface(
    manifest: &Value,
    content: &hsm_api_contract::surface::SurfaceDraft,
) -> bool {
    manifest
        .pointer("/ui/surfaces")
        .and_then(Value::as_array)
        .is_some_and(|surfaces| {
            surfaces.iter().any(|surface| {
                surface.get("schema").and_then(Value::as_str)
                    == Some(hsm_api_contract::surface::SURFACE_SCHEMA_V0)
                    && surface.get("kind").and_then(Value::as_str) == Some(content.kind.as_str())
            })
        })
}

/// Dispatch guarded outbound HTTP with no ambient headers, credentials, or
/// redirect following. The shared outbound client validates and pins DNS
/// before durable quota admission, so SSRF refusal consumes no authority.
async fn dispatch_http_request(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    request: CapabilityRequest,
) -> Result<ExtensionHttpDispatch, ExtensionDispatchError> {
    let CapabilityRequest::Http { method, url } = request else {
        return Err(ExtensionDispatchError::Unsupported(
            request.required_grant().to_string(),
        ));
    };
    let typed_request = CapabilityRequest::Http {
        method: method.clone(),
        url: url.clone(),
    };
    // Apply the typed mediation rules before DNS work.
    let mut static_policy = HostPolicy::new(
        vec![HTTP_CAPABILITY.to_string()],
        HashMap::from([(HTTP_CAPABILITY.to_string(), 1)]),
    );
    admit_request(&mut static_policy, &typed_request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;
    let (client, governed_url) = crate::tools::security::governed_outbound_client(&url)
        .await
        .map_err(ExtensionDispatchError::Refused)?;
    let origin = governed_url.origin().ascii_serialization();
    let target_digest = format!("{:x}", Sha256::digest(governed_url.as_str().as_bytes()));
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| ExtensionDispatchError::Refused("invalid HTTP method".into()))?;
    dispatch_http_after_guard(
        pool,
        company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        typed_request,
        origin,
        target_digest,
        || async move {
            let response = client
                .request(method, governed_url)
                .timeout(std::time::Duration::from_secs(30))
                .send()
                .await
                .map_err(|_| "governed HTTP transport failed".to_string())?;
            let status = response.status().as_u16();
            let body =
                super::openapi_connector::read_response_capped(response, MAX_HTTP_RESPONSE_BYTES)
                    .await?;
            Ok((status, body))
        },
    )
    .await
}

async fn dispatch_http_after_guard<F, Fut>(
    pool: &PgPool,
    company_id: Uuid,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    request: CapabilityRequest,
    origin: String,
    target_digest: String,
    execute: F,
) -> Result<ExtensionHttpDispatch, ExtensionDispatchError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(u16, String), String>>,
{
    let origin_grant = format!("http:origin:{origin}");
    let mut tx = pool.begin().await?;
    let grants: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"UPDATE company_extension_host_run_quotas q
           SET remaining=remaining-1, updated_at=now()
           FROM company_extensions ce, agent_runs ar
           WHERE q.company_id=$1 AND q.extension_row_id=$2
             AND q.generation_epoch=$3 AND q.run_id=$4 AND q.capability=$5
             AND q.remaining>0
             AND ce.id=q.extension_row_id AND ce.company_id=q.company_id
             AND ce.status='trusted' AND ce.generation_epoch=q.generation_epoch
             AND ce.granted_capabilities ? $5
             AND ce.granted_capabilities ? $6
             AND ar.id=q.run_id AND ar.company_id=q.company_id AND ar.status='running'
             AND NOT EXISTS (
                 SELECT 1 FROM company_extension_kill_switches ks
                 WHERE ks.active=TRUE AND (
                       ks.scope='global'
                    OR (ks.scope='company' AND ks.company_id=q.company_id)
                    OR (ks.scope='extension' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id)
                    OR (ks.scope='version' AND ks.company_id=q.company_id AND ks.extension_id=ce.extension_id AND ks.version=ce.version)
                    OR (ks.scope='run' AND ks.company_id=q.company_id AND ks.run_id=q.run_id)
                 )
             )
           RETURNING ce.granted_capabilities"#,
    )
    .bind(company_id)
    .bind(extension_row_id)
    .bind(generation_epoch)
    .bind(run_id)
    .bind(HTTP_CAPABILITY)
    .bind(&origin_grant)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(grants) = grants else {
        tx.rollback().await?;
        return Err(ExtensionDispatchError::Refused(
            "trust, generation, run, origin grant, kill-switch, or HTTP quota admission failed"
                .into(),
        ));
    };
    let grants = grants
        .0
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut policy = HostPolicy::new(grants, HashMap::from([(HTTP_CAPABILITY.to_string(), 1)]));
    admit_request(&mut policy, &request)
        .map_err(|error| ExtensionDispatchError::Refused(format!("{error:?}")))?;
    let invocation_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_admitted',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": HTTP_CAPABILITY,
        "method": match request { CapabilityRequest::Http { ref method, .. } => method, _ => unreachable!() },
        "origin": &origin,
        "target_sha256": target_digest,
        "target_excluded": true,
    }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut execution = Box::pin(execute());
    let revocation = wait_for_invocation_revocation(
        pool,
        company_id,
        extension_row_id,
        generation_epoch,
        run_id,
    );
    tokio::pin!(revocation);
    let (status, raw_response) = tokio::select! {
        result = &mut execution => result.map_err(ExtensionDispatchError::Refused)?,
        revoked = &mut revocation => {
            let reason = revoked.map_err(ExtensionDispatchError::Db)?;
            drop(execution);
            sqlx::query(
                r#"INSERT INTO governance_events
                       (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
                   VALUES ($1, 'extension_host', 'authored_extension_host_cancelled',
                           'company_extension', $2, $3, 'warning', 'system')"#,
            )
            .bind(company_id)
            .bind(extension_row_id.to_string())
            .bind(json!({
                "schema": "company_os.extension_host_receipt.v1",
                "invocation_id": invocation_id,
                "run_id": run_id,
                "generation_epoch": generation_epoch,
                "capability": HTTP_CAPABILITY,
                "origin": &origin,
                "reason": reason,
                "target_excluded": true,
                "response_excluded": true,
            }))
            .execute(pool)
            .await?;
            return Err(ExtensionDispatchError::Cancelled(reason));
        }
    };
    let (response, truncated) = cap_response(&policy, &raw_response);
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, 'extension_host', 'authored_extension_host_completed',
                   'company_extension', $2, $3, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(extension_row_id.to_string())
    .bind(json!({
        "schema": "company_os.extension_host_receipt.v1",
        "invocation_id": invocation_id,
        "run_id": run_id,
        "generation_epoch": generation_epoch,
        "capability": HTTP_CAPABILITY,
        "origin": &origin,
        "status": status,
        "response_bytes": raw_response.len(),
        "response_truncated": truncated,
        "target_excluded": true,
        "response_excluded": true,
    }))
    .execute(pool)
    .await
    .map_err(ExtensionDispatchError::CompletionReceiptFailed)?;
    Ok(ExtensionHttpDispatch {
        status,
        response,
        truncated,
    })
}

/// Token-aware wrappers for the remaining typed hostcalls. They preserve the
/// existing receipt/quota implementations while making the universal token
/// check unavoidable for new transport adapters.
pub async fn dispatch_exec_request_with_token(
    pool: &PgPool,
    registry: &mut ToolRegistry,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    token: &CapabilityToken,
    request: CapabilityRequest,
) -> Result<ExtensionToolDispatch, ExtensionDispatchError> {
    let resource = match &request {
        CapabilityRequest::Exec { argv } => ExtensionResourceScope::Exact {
            resource_type: "executable".into(),
            resource_id: argv
                .first()
                .and_then(|program| program.rsplit('/').next())
                .unwrap_or_default()
                .to_string(),
        },
        _ => ExtensionResourceScope::Invocation,
    };
    authorize_token_for_host(
        pool,
        context,
        extension_row_id,
        generation_epoch,
        run_id,
        token,
        EXEC_CAPABILITY,
        &resource,
    )
    .await?;
    dispatch_exec_request(
        pool,
        registry,
        context.company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        request,
    )
    .await
}

pub async fn dispatch_session_request_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    host_session_id: &str,
    token: &CapabilityToken,
    request: CapabilityRequest,
) -> Result<ExtensionSessionDispatch, ExtensionDispatchError> {
    let resource = ExtensionResourceScope::Exact {
        resource_type: "dialogue_session".into(),
        resource_id: host_session_id.into(),
    };
    authorize_token_for_host(
        pool,
        context,
        extension_row_id,
        generation_epoch,
        run_id,
        token,
        SESSION_CAPABILITY,
        &resource,
    )
    .await?;
    dispatch_session_request(
        pool,
        context.company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        host_session_id,
        request,
    )
    .await
}

pub async fn dispatch_governance_request_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    token: &CapabilityToken,
    request: CapabilityRequest,
) -> Result<ExtensionGovernanceDispatch, ExtensionDispatchError> {
    let required = request.required_grant();
    let resource = match &request {
        CapabilityRequest::Ui { .. } => ExtensionResourceScope::Exact {
            resource_type: "operator_ui".into(),
            resource_id: run_id.to_string(),
        },
        CapabilityRequest::SurfacePublish { .. } => ExtensionResourceScope::Exact {
            resource_type: "company_surface".into(),
            resource_id: run_id.to_string(),
        },
        CapabilityRequest::Event { topic } => ExtensionResourceScope::Exact {
            resource_type: "event_topic".into(),
            resource_id: topic.clone(),
        },
        _ => ExtensionResourceScope::Invocation,
    };
    authorize_token_for_host(
        pool,
        context,
        extension_row_id,
        generation_epoch,
        run_id,
        token,
        required,
        &resource,
    )
    .await?;
    dispatch_governance_request(
        pool,
        context.company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        request,
    )
    .await
}

pub async fn dispatch_http_request_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    generation_epoch: i64,
    run_id: Uuid,
    token: &CapabilityToken,
    request: CapabilityRequest,
) -> Result<ExtensionHttpDispatch, ExtensionDispatchError> {
    let resource = match &request {
        CapabilityRequest::Http { url, .. } => {
            let parsed = url::Url::parse(url).map_err(|_| {
                ExtensionDispatchError::Refused("HTTP resource URL is invalid".into())
            })?;
            ExtensionResourceScope::Exact {
                resource_type: "network_origin".into(),
                resource_id: parsed.origin().ascii_serialization(),
            }
        }
        _ => ExtensionResourceScope::Invocation,
    };
    authorize_token_for_host(
        pool,
        context,
        extension_row_id,
        generation_epoch,
        run_id,
        token,
        HTTP_CAPABILITY,
        &resource,
    )
    .await?;
    dispatch_http_request(
        pool,
        context.company_id,
        extension_row_id,
        generation_epoch,
        run_id,
        request,
    )
    .await
}

/// Token-aware namespaced state wrappers for universal transport adapters.
/// The state module performs the same database-bound token recheck and keeps
/// CAS/receipt semantics in one implementation; these wrappers only provide
/// the canonical host-dispatch error surface.
#[allow(clippy::too_many_arguments)]
pub async fn dispatch_artifact_register_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    artifact_name: &str,
    blob_artifact_id: Uuid,
    media_type: &str,
    content_digest: &str,
    size_bytes: i64,
    metadata: Value,
) -> Result<super::extension_artifacts::ExtensionArtifactEntry, ExtensionDispatchError> {
    super::extension_artifacts::register_artifact(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        artifact_name,
        blob_artifact_id,
        media_type,
        content_digest,
        size_bytes,
        metadata,
    )
    .await
    .map_err(Into::into)
}

pub async fn dispatch_artifact_list_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    limit: i64,
) -> Result<Vec<super::extension_artifacts::ExtensionArtifactEntry>, ExtensionDispatchError> {
    super::extension_artifacts::list_artifacts(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        limit,
    )
    .await
    .map_err(Into::into)
}

pub async fn dispatch_artifact_delete_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    artifact_id: Uuid,
) -> Result<super::extension_artifacts::ExtensionArtifactEntry, ExtensionDispatchError> {
    super::extension_artifacts::delete_artifact(pool, context, extension_row_id, token, artifact_id)
        .await
        .map_err(Into::into)
}

pub async fn dispatch_state_get_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    state_key: &str,
) -> Result<Option<super::extension_state::ExtensionStateEntry>, ExtensionDispatchError> {
    super::extension_state::get_state(pool, context, extension_row_id, token, namespace, state_key)
        .await
        .map_err(Into::into)
}

pub async fn dispatch_state_list_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    limit: i64,
) -> Result<Vec<super::extension_state::ExtensionStateEntry>, ExtensionDispatchError> {
    super::extension_state::list_state(pool, context, extension_row_id, token, namespace, limit)
        .await
        .map_err(Into::into)
}

pub async fn dispatch_state_put_cas_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    state_key: &str,
    expected_version: Option<i64>,
    value: Value,
) -> Result<super::extension_state::ExtensionStateEntry, ExtensionDispatchError> {
    super::extension_state::put_state_cas(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        state_key,
        expected_version,
        value,
    )
    .await
    .map_err(Into::into)
}

pub async fn dispatch_state_delete_cas_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    namespace: &str,
    state_key: &str,
    expected_version: i64,
) -> Result<super::extension_state::ExtensionStateEntry, ExtensionDispatchError> {
    super::extension_state::delete_state_cas(
        pool,
        context,
        extension_row_id,
        token,
        namespace,
        state_key,
        expected_version,
    )
    .await
    .map_err(Into::into)
}

/// Canonical prepare/commit/verify wrappers used by every transport adapter.
/// The effect service owns token rechecks, CAS fencing, receipts, and event
/// append; adapters cannot implement a weaker settlement path.
pub async fn dispatch_effect_prepare_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    policy_authorization_id: Uuid,
    effect: ExtensionEffect,
) -> Result<super::extension_effects::ExtensionEffectOperation, ExtensionDispatchError> {
    super::extension_effects::prepare_effect_operation_with_authorization(
        pool,
        context,
        extension_row_id,
        token,
        policy_authorization_id,
        effect,
    )
    .await
    .map_err(Into::into)
}

pub async fn dispatch_effect_transition_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    expected_state_version: i64,
    effect: ExtensionEffect,
) -> Result<super::extension_effects::ExtensionEffectOperation, ExtensionDispatchError> {
    super::extension_effects::transition_effect_operation(
        pool,
        context,
        extension_row_id,
        token,
        expected_state_version,
        effect,
    )
    .await
    .map_err(Into::into)
}

pub async fn dispatch_effect_get_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    operation_id: Uuid,
) -> Result<Option<super::extension_effects::ExtensionEffectOperation>, ExtensionDispatchError> {
    super::extension_effects::get_effect_operation(
        pool,
        context,
        extension_row_id,
        token,
        operation_id,
    )
    .await
    .map_err(Into::into)
}

pub async fn dispatch_effect_reconciliation_list_with_token(
    pool: &PgPool,
    context: super::extension_trust::CapabilityTokenContext,
    extension_row_id: Uuid,
    token: &CapabilityToken,
    limit: i64,
) -> Result<Vec<super::extension_effects::ExtensionEffectOperation>, ExtensionDispatchError> {
    super::extension_effects::list_reconciliation_required(
        pool,
        context,
        extension_row_id,
        token,
        limit,
    )
    .await
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::dialogue_store::DialogueStore;
    use crate::company_os::extension_trust::{
        TrustedSigner, canonical_manifest_bytes, canonical_manifest_hash, grant_capabilities,
        register_extension, transition_extension,
    };
    use crate::tools::{Tool, ToolAnnotations, ToolOutput, ToolPermissionContext};
    use async_trait::async_trait;
    use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
    use ed25519_dalek::{Signer, SigningKey};
    use hsm_core::CompanyId;
    use hsm_core::dialogue_event::{
        DialogueEvent, DialogueEventId, DialogueEventPayload, ThreadId,
    };
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct CountingTool {
        name: &'static str,
        executions: Arc<AtomicUsize>,
    }

    struct ActiveLease(Arc<AtomicUsize>);

    impl Drop for ActiveLease {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct SlowTool {
        active: Arc<AtomicUsize>,
        started: Arc<tokio::sync::Notify>,
    }

    struct RecordingSandboxTool {
        executions: Arc<AtomicUsize>,
        parameters: Arc<Mutex<Vec<Value>>>,
    }

    struct SlowSandboxTool {
        active: Arc<AtomicUsize>,
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl Tool for SlowTool {
        fn name(&self) -> &str {
            "extension_probe"
        }

        fn description(&self) -> &str {
            "cancellation-aware extension dispatch probe"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> ToolAnnotations {
            ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: Vec::new(),
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.active.fetch_add(1, Ordering::SeqCst);
            let _lease = ActiveLease(self.active.clone());
            self.started.notify_waiters();
            std::future::pending::<()>().await;
            unreachable!("slow cancellation probe must be dropped")
        }
    }

    #[async_trait]
    impl Tool for RecordingSandboxTool {
        fn name(&self) -> &str {
            SANDBOX_TOOL_NAME
        }

        fn description(&self) -> &str {
            "canonical extension sandbox parameter probe"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> ToolAnnotations {
            ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: Vec::new(),
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            self.parameters.lock().unwrap().push(params);
            ToolOutput::success("RAW_EXEC_OUTPUT_MUST_NOT_ENTER_RECEIPTS")
        }
    }

    #[async_trait]
    impl Tool for SlowSandboxTool {
        fn name(&self) -> &str {
            SANDBOX_TOOL_NAME
        }

        fn description(&self) -> &str {
            "cancellation-aware canonical sandbox probe"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> ToolAnnotations {
            ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: Vec::new(),
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.active.fetch_add(1, Ordering::SeqCst);
            let _lease = ActiveLease(self.active.clone());
            self.started.notify_waiters();
            std::future::pending::<()>().await;
            unreachable!("slow sandbox cancellation probe must be dropped")
        }
    }

    #[async_trait]
    impl Tool for CountingTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "extension dispatch side-effect probe"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        fn annotations(&self) -> ToolAnnotations {
            ToolAnnotations {
                safety: Some("safe".into()),
                effect: Some("read_only".into()),
                permissions: Vec::new(),
                approval: Some("none".into()),
                compaction: None,
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("probe-ok")
        }
    }

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Extension Dispatch Co') RETURNING id",
        )
        .bind(format!("extension-dispatch-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .unwrap()
    }

    fn signed_manifest_for(extension_id: &str, capabilities: &[&str]) -> (Value, String) {
        let key = SigningKey::from_bytes(&[11_u8; 32]);
        let mut manifest = json!({
            "extension_id": extension_id,
            "version": "1.0.0",
            "publisher": "dispatch-test",
            "capabilities": capabilities,
            "signer": "dispatch-key"
        });
        if capabilities.contains(&SURFACE_PUBLISH_CAPABILITY) {
            manifest["ui"] = json!({"surfaces":[{
                "id":"run-review",
                "kind":"run_review",
                "schema":hsm_api_contract::surface::SURFACE_SCHEMA_V0
            }]});
        }
        let signature = key.sign(&canonical_manifest_bytes(&manifest));
        manifest["signature"] = json!(BASE64.encode(signature.to_bytes()));
        (manifest, BASE64.encode(key.verifying_key().as_bytes()))
    }

    #[test]
    fn extension_surface_kind_requires_a_signed_manifest_declaration() {
        let content: hsm_api_contract::surface::SurfaceDraft = serde_json::from_value(json!({
            "schema":hsm_api_contract::surface::SURFACE_SCHEMA_V0,
            "kind":"run_review",
            "title":"Review",
            "runId":"00000000-0000-4000-8000-000000000001",
            "tree":{"type":"text","key":"summary","text":"Ready"}
        }))
        .unwrap();
        let declared = json!({"ui":{"surfaces":[{
            "kind":"run_review",
            "schema":hsm_api_contract::surface::SURFACE_SCHEMA_V0
        }]}});
        let wrong_kind = json!({"ui":{"surfaces":[{
            "kind":"agent_dashboard",
            "schema":hsm_api_contract::surface::SURFACE_SCHEMA_V0
        }]}});
        assert!(manifest_declares_surface(&declared, &content));
        assert!(!manifest_declares_surface(&wrong_kind, &content));
    }

    fn signed_manifest() -> (Value, String) {
        signed_manifest_for("ext.dispatch", &["tool:invoke", "tool:extension_probe"])
    }

    async fn trusted_extension(
        pool: &PgPool,
        company_id: Uuid,
        extension_id: &str,
        capabilities: &[&str],
    ) -> super::super::extension_trust::ExtensionRow {
        let (manifest, public_key) = signed_manifest_for(extension_id, capabilities);
        let hash = canonical_manifest_hash(&manifest);
        let staged = register_extension(
            pool,
            company_id,
            &manifest,
            &hash,
            true,
            &[TrustedSigner {
                signer: "dispatch-key",
                public_key_base64: &public_key,
            }],
        )
        .await
        .unwrap();
        grant_capabilities(pool, company_id, staged.id, capabilities)
            .await
            .unwrap();
        transition_extension(pool, company_id, staged.id, "reviewed", None)
            .await
            .unwrap();
        transition_extension(
            pool,
            company_id,
            staged.id,
            "trusted",
            Some("operator@example.test"),
        )
        .await
        .unwrap()
    }

    fn seed_dialogue_session(root: &std::path::Path, company_id: Uuid, session_id: &str) {
        let dir = root
            .join("coder_sessions")
            .join(format!("{session_id}.dialogue"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = DialogueStore::open(&dir).unwrap();
        let thread_id = ThreadId(Uuid::new_v4());
        let mut parent = None;
        for (sequence, text) in [
            "DIALOGUE_OLD_MUST_BE_OUTSIDE_WINDOW",
            "DIALOGUE_RECENT_ONE",
            "DIALOGUE_RECENT_TWO",
        ]
        .into_iter()
        .enumerate()
        {
            let event_id = DialogueEventId(Uuid::new_v4());
            store
                .append(&DialogueEvent::new(
                    event_id,
                    parent,
                    sequence as u64,
                    1_700_000_000_000 + sequence as u64,
                    CompanyId(company_id),
                    thread_id,
                    DialogueEventPayload::UserMessage { text: text.into() },
                ))
                .unwrap();
            parent = Some(event_id);
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn trust_generation_grants_kill_switch_and_quota_gate_tool_side_effects(pool: PgPool) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (manifest, public_key) = signed_manifest();
        let hash = canonical_manifest_hash(&manifest);
        let staged = register_extension(
            &pool,
            company_id,
            &manifest,
            &hash,
            true,
            &[TrustedSigner {
                signer: "dispatch-key",
                public_key_base64: &public_key,
            }],
        )
        .await
        .unwrap();
        assert!(
            configure_run_tool_quota(
                &pool,
                company_id,
                staged.id,
                staged.generation_epoch,
                run_id,
                1,
            )
            .await
            .is_err()
        );

        grant_capabilities(
            &pool,
            company_id,
            staged.id,
            &["tool:invoke", "tool:extension_probe"],
        )
        .await
        .unwrap();
        let reviewed = transition_extension(&pool, company_id, staged.id, "reviewed", None)
            .await
            .unwrap();
        let trusted = transition_extension(
            &pool,
            company_id,
            staged.id,
            "trusted",
            Some("operator@example.test"),
        )
        .await
        .unwrap();
        assert!(trusted.generation_epoch > reviewed.generation_epoch);
        let foreign_company = company(&pool).await;
        let cross_tenant = sqlx::query(
            r#"INSERT INTO company_extension_host_run_quotas
                   (company_id,extension_row_id,generation_epoch,run_id,capability,configured_limit,remaining)
               VALUES($1,$2,$3,$4,'tool:invoke',1,1)"#,
        )
        .bind(foreign_company)
        .bind(trusted.id)
        .bind(trusted.generation_epoch)
        .bind(run_id)
        .execute(&pool)
        .await;
        assert!(
            cross_tenant.is_err(),
            "database constraints must reject cross-tenant extension/run quotas"
        );

        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(CountingTool {
            name: "extension_probe",
            executions: executions.clone(),
        }));
        registry.register(Arc::new(CountingTool {
            name: "not_granted",
            executions: executions.clone(),
        }));
        configure_run_tool_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            1,
        )
        .await
        .unwrap();

        let call = |tool_name: &str| CapabilityRequest::Tool {
            tool_name: tool_name.to_string(),
            arguments: json!({"secret": "RAW_ARGUMENT_MUST_NOT_ENTER_RECEIPTS"}),
        };
        assert!(
            dispatch_tool_request(
                &pool,
                &mut registry,
                company_id,
                trusted.id,
                trusted.generation_epoch - 1,
                run_id,
                call("extension_probe"),
            )
            .await
            .is_err()
        );
        assert!(
            dispatch_tool_request(
                &pool,
                &mut registry,
                company_id,
                trusted.id,
                trusted.generation_epoch,
                run_id,
                call("not_granted"),
            )
            .await
            .is_err()
        );
        assert_eq!(executions.load(Ordering::SeqCst), 0);

        let dispatched = dispatch_tool_request(
            &pool,
            &mut registry,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            call("extension_probe"),
        )
        .await
        .unwrap();
        assert!(dispatched.success, "{dispatched:?}");
        assert_eq!(dispatched.response, "probe-ok");
        assert_eq!(executions.load(Ordering::SeqCst), 1);
        assert!(
            dispatch_tool_request(
                &pool,
                &mut registry,
                company_id,
                trusted.id,
                trusted.generation_epoch,
                run_id,
                call("extension_probe"),
            )
            .await
            .is_err()
        );
        assert_eq!(executions.load(Ordering::SeqCst), 1);

        configure_run_tool_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            1,
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_extension_kill_switches(company_id,scope,run_id,reason) VALUES($1,'run',$2,'test stop')",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            dispatch_tool_request(
                &pool,
                &mut registry,
                company_id,
                trusted.id,
                trusted.generation_epoch,
                run_id,
                call("extension_probe"),
            )
            .await
            .is_err()
        );
        assert_eq!(executions.load(Ordering::SeqCst), 1);

        let receipts: Vec<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%' ORDER BY created_at",
        )
        .bind(company_id)
        .bind(trusted.id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            receipts.len(),
            2,
            "one admission and one completion receipt"
        );
        assert!(receipts.iter().all(|receipt| {
            !receipt
                .to_string()
                .contains("RAW_ARGUMENT_MUST_NOT_ENTER_RECEIPTS")
        }));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_active_hostcall_drains_when_its_run_kill_switch_activates(pool: PgPool) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-drain-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (manifest, public_key) = signed_manifest();
        let hash = canonical_manifest_hash(&manifest);
        let staged = register_extension(
            &pool,
            company_id,
            &manifest,
            &hash,
            true,
            &[TrustedSigner {
                signer: "dispatch-key",
                public_key_base64: &public_key,
            }],
        )
        .await
        .unwrap();
        grant_capabilities(
            &pool,
            company_id,
            staged.id,
            &["tool:invoke", "tool:extension_probe"],
        )
        .await
        .unwrap();
        transition_extension(&pool, company_id, staged.id, "reviewed", None)
            .await
            .unwrap();
        let trusted = transition_extension(
            &pool,
            company_id,
            staged.id,
            "trusted",
            Some("operator@example.test"),
        )
        .await
        .unwrap();
        configure_run_tool_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            1,
        )
        .await
        .unwrap();

        let active = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(tokio::sync::Notify::new());
        let started_wait = started.notified();
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(SlowTool {
            active: active.clone(),
            started: started.clone(),
        }));
        let dispatch_pool = pool.clone();
        let extension_row_id = trusted.id;
        let generation_epoch = trusted.generation_epoch;
        let dispatch = tokio::spawn(async move {
            dispatch_tool_request(
                &dispatch_pool,
                &mut registry,
                company_id,
                extension_row_id,
                generation_epoch,
                run_id,
                CapabilityRequest::Tool {
                    tool_name: "extension_probe".into(),
                    arguments: json!({}),
                },
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), started_wait)
            .await
            .expect("slow hostcall started");
        assert_eq!(active.load(Ordering::SeqCst), 1);

        sqlx::query(
            "INSERT INTO company_extension_kill_switches(company_id,scope,run_id,reason) VALUES($1,'run',$2,'drain active invocation')",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), dispatch)
            .await
            .expect("active invocation drained before deadline")
            .expect("dispatch task joined");
        assert!(matches!(result, Err(ExtensionDispatchError::Cancelled(_))));
        assert_eq!(
            active.load(Ordering::SeqCst),
            0,
            "dropping the registry future must drain active tool state"
        );
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%' ORDER BY created_at",
        )
        .bind(company_id)
        .bind(extension_row_id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            actions,
            vec![
                "authored_extension_host_admitted".to_string(),
                "authored_extension_host_cancelled".to_string(),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn exec_mediation_exact_grant_quota_and_host_owned_parameters_gate_sandbox(pool: PgPool) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-exec-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.exec.dispatch",
            &[EXEC_CAPABILITY, "exec:program:rg"],
        )
        .await;
        configure_run_exec_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            1,
        )
        .await
        .unwrap();

        let executions = Arc::new(AtomicUsize::new(0));
        let parameters = Arc::new(Mutex::new(Vec::new()));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(RecordingSandboxTool {
            executions: executions.clone(),
            parameters: parameters.clone(),
        }));

        let shell = dispatch_exec_request(
            &pool,
            &mut registry,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Exec {
                argv: vec!["/bin/sh".into(), "-lc".into(), "RAW_SHELL_ESCAPE".into()],
            },
        )
        .await;
        assert!(matches!(shell, Err(ExtensionDispatchError::Refused(_))));

        let ungranted = dispatch_exec_request(
            &pool,
            &mut registry,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Exec {
                argv: vec!["git".into(), "status".into()],
            },
        )
        .await;
        assert!(matches!(ungranted, Err(ExtensionDispatchError::Refused(_))));
        assert_eq!(executions.load(Ordering::SeqCst), 0);
        let remaining: i64 = sqlx::query_scalar(
            "SELECT remaining FROM company_extension_host_run_quotas WHERE company_id=$1 AND extension_row_id=$2 AND run_id=$3 AND capability=$4",
        )
        .bind(company_id)
        .bind(trusted.id)
        .bind(run_id)
        .bind(EXEC_CAPABILITY)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 1, "refusals before admission consume no quota");

        let dispatched = dispatch_exec_request(
            &pool,
            &mut registry,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Exec {
                argv: vec!["rg".into(), "RAW_ARGV_MUST_NOT_ENTER_RECEIPTS".into()],
            },
        )
        .await
        .unwrap();
        assert!(dispatched.success, "{dispatched:?}");
        assert_eq!(executions.load(Ordering::SeqCst), 1);

        {
            let observed = parameters.lock().unwrap();
            assert_eq!(observed.len(), 1);
            let params = observed.first().unwrap();
            assert_eq!(params.get("image"), Some(&json!(EXTENSION_SANDBOX_IMAGE)));
            assert_eq!(params.get("network"), Some(&json!(false)));
            assert_eq!(params.get("read_only"), Some(&json!(true)));
            assert_eq!(
                params.get("timeout_ms"),
                Some(&json!(EXTENSION_SANDBOX_TIMEOUT_MS))
            );
            assert_eq!(
                params.get("max_output_bytes"),
                Some(&json!(EXTENSION_SANDBOX_MAX_OUTPUT_BYTES))
            );
            assert!(params.get("command").is_none());
            assert!(params.get("env").is_none());
            assert!(params.get("env_allowlist").is_none());
        }

        let exhausted = dispatch_exec_request(
            &pool,
            &mut registry,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Exec {
                argv: vec!["rg".into(), "second".into()],
            },
        )
        .await;
        assert!(matches!(exhausted, Err(ExtensionDispatchError::Refused(_))));
        assert_eq!(executions.load(Ordering::SeqCst), 1);

        let receipts: Vec<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%' ORDER BY created_at",
        )
        .bind(company_id)
        .bind(trusted.id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(receipts.len(), 2);
        let receipts = serde_json::to_string(&receipts).unwrap();
        assert!(!receipts.contains("RAW_ARGV_MUST_NOT_ENTER_RECEIPTS"));
        assert!(!receipts.contains("RAW_EXEC_OUTPUT_MUST_NOT_ENTER_RECEIPTS"));
        assert!(!receipts.contains("RAW_SHELL_ESCAPE"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn active_exec_drains_when_its_run_kill_switch_activates(pool: PgPool) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-exec-drain') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.exec.drain",
            &[EXEC_CAPABILITY, "exec:program:rg"],
        )
        .await;
        configure_run_exec_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            1,
        )
        .await
        .unwrap();

        let active = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(tokio::sync::Notify::new());
        let started_wait = started.notified();
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(SlowSandboxTool {
            active: active.clone(),
            started: started.clone(),
        }));
        let dispatch_pool = pool.clone();
        let extension_row_id = trusted.id;
        let generation_epoch = trusted.generation_epoch;
        let dispatch = tokio::spawn(async move {
            dispatch_exec_request(
                &dispatch_pool,
                &mut registry,
                company_id,
                extension_row_id,
                generation_epoch,
                run_id,
                CapabilityRequest::Exec {
                    argv: vec!["rg".into(), "pattern".into()],
                },
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), started_wait)
            .await
            .expect("slow sandbox hostcall started");
        assert_eq!(active.load(Ordering::SeqCst), 1);

        sqlx::query(
            "INSERT INTO company_extension_kill_switches(company_id,scope,run_id,reason) VALUES($1,'run',$2,'drain active sandbox')",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), dispatch)
            .await
            .expect("active sandbox invocation drained before deadline")
            .expect("dispatch task joined");
        assert!(matches!(result, Err(ExtensionDispatchError::Cancelled(_))));
        assert_eq!(active.load(Ordering::SeqCst), 0);
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%' ORDER BY created_at",
        )
        .bind(company_id)
        .bind(extension_row_id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            actions,
            vec![
                "authored_extension_host_admitted".to_string(),
                "authored_extension_host_cancelled".to_string(),
            ]
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn session_read_uses_host_owned_company_scoped_active_dialogue_window(pool: PgPool) {
        let home = tempfile::tempdir().unwrap();
        let company_id = company(&pool).await;
        sqlx::query("UPDATE companies SET hsmii_home=$2 WHERE id=$1")
            .bind(company_id)
            .bind(home.path().to_string_lossy().to_string())
            .execute(&pool)
            .await
            .unwrap();
        seed_dialogue_session(home.path(), company_id, "host-session");
        seed_dialogue_session(home.path(), Uuid::new_v4(), "foreign-session");

        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-session') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.session.dispatch",
            &[SESSION_CAPABILITY],
        )
        .await;
        configure_run_capability_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            SESSION_CAPABILITY,
            1,
        )
        .await
        .unwrap();

        let traversal = dispatch_session_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            "../foreign-session",
            CapabilityRequest::Session { recent_turns: 2 },
        )
        .await;
        assert!(matches!(traversal, Err(ExtensionDispatchError::Refused(_))));
        let invalid_window = dispatch_session_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            "host-session",
            CapabilityRequest::Session { recent_turns: 0 },
        )
        .await;
        assert!(matches!(
            invalid_window,
            Err(ExtensionDispatchError::Refused(_))
        ));
        let remaining: i64 = sqlx::query_scalar(
            "SELECT remaining FROM company_extension_host_run_quotas WHERE company_id=$1 AND extension_row_id=$2 AND run_id=$3 AND capability=$4",
        )
        .bind(company_id)
        .bind(trusted.id)
        .bind(run_id)
        .bind(SESSION_CAPABILITY)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            remaining, 1,
            "invalid host context/request consumes no quota"
        );

        let read = dispatch_session_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            "host-session",
            CapabilityRequest::Session { recent_turns: 2 },
        )
        .await
        .unwrap();
        assert!(!read.truncated);
        assert!(read.response.contains("DIALOGUE_RECENT_ONE"));
        assert!(read.response.contains("DIALOGUE_RECENT_TWO"));
        assert!(
            !read
                .response
                .contains("DIALOGUE_OLD_MUST_BE_OUTSIDE_WINDOW")
        );

        let exhausted = dispatch_session_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            "host-session",
            CapabilityRequest::Session { recent_turns: 1 },
        )
        .await;
        assert!(matches!(exhausted, Err(ExtensionDispatchError::Refused(_))));

        configure_run_capability_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            SESSION_CAPABILITY,
            1,
        )
        .await
        .unwrap();
        let foreign = dispatch_session_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            "foreign-session",
            CapabilityRequest::Session { recent_turns: 1 },
        )
        .await;
        assert!(matches!(foreign, Err(ExtensionDispatchError::Refused(_))));

        let receipts: Vec<(String, Value)> = sqlx::query_as(
            "SELECT action,payload FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%' ORDER BY created_at,id",
        )
        .bind(company_id)
        .bind(trusted.id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(receipts.len(), 4);
        let actions: Vec<&str> = receipts.iter().map(|(action, _)| action.as_str()).collect();
        assert_eq!(
            actions
                .iter()
                .filter(|action| **action == "authored_extension_host_admitted")
                .count(),
            2
        );
        assert_eq!(
            actions
                .iter()
                .filter(|action| **action == "authored_extension_host_completed")
                .count(),
            1
        );
        assert_eq!(
            actions
                .iter()
                .filter(|action| **action == "authored_extension_host_failed")
                .count(),
            1
        );
        let serialized = serde_json::to_string(&receipts).unwrap();
        assert!(!serialized.contains("host-session"));
        assert!(!serialized.contains("DIALOGUE_RECENT_ONE"));
        assert!(!serialized.contains("DIALOGUE_RECENT_TWO"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn ui_and_event_requests_surface_atomically_with_quota_and_redacted_receipts(
        pool: PgPool,
    ) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-governance') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.governance.dispatch",
            &[UI_CAPABILITY, EVENT_CAPABILITY],
        )
        .await;
        for capability in [UI_CAPABILITY, EVENT_CAPABILITY] {
            configure_run_capability_quota(
                &pool,
                company_id,
                trusted.id,
                trusted.generation_epoch,
                run_id,
                capability,
                1,
            )
            .await
            .unwrap();
        }

        let invalid = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Event {
                topic: "unsafe topic".into(),
            },
        )
        .await;
        assert!(matches!(invalid, Err(ExtensionDispatchError::Refused(_))));

        let raw_prompt = "Review build sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY now";
        let ui = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Ui {
                message: raw_prompt.into(),
            },
        )
        .await
        .unwrap();
        let event = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Event {
                topic: "extension.ready/v1".into(),
            },
        )
        .await
        .unwrap();
        assert_ne!(ui.event_id, event.event_id);

        let exhausted = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Ui {
                message: "second prompt".into(),
            },
        )
        .await;
        assert!(matches!(exhausted, Err(ExtensionDispatchError::Refused(_))));

        configure_run_capability_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            EVENT_CAPABILITY,
            1,
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_extension_kill_switches(company_id,scope,run_id,reason) VALUES($1,'run',$2,'stop governance')",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
        let killed = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Event {
                topic: "extension.after_kill".into(),
            },
        )
        .await;
        assert!(matches!(killed, Err(ExtensionDispatchError::Refused(_))));

        let events: Vec<(String, Value)> = sqlx::query_as(
            "SELECT action,payload FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND (action LIKE 'authored_extension_host_%' OR action IN ('authored_extension_ui_prompt','authored_extension_event')) ORDER BY created_at,id",
        )
        .bind(company_id)
        .bind(trusted.id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            events.len(),
            6,
            "two atomic admitted/surfaced/completed triples"
        );
        let mut actions_by_invocation: HashMap<String, Vec<String>> = HashMap::new();
        for (action, payload) in &events {
            let invocation_id = payload
                .get("invocation_id")
                .and_then(Value::as_str)
                .expect("every atomic governance row carries invocation_id");
            actions_by_invocation
                .entry(invocation_id.to_string())
                .or_default()
                .push(action.clone());
        }
        assert_eq!(actions_by_invocation.len(), 2);
        let mut triples: Vec<Vec<String>> = actions_by_invocation
            .into_values()
            .map(|mut actions| {
                actions.sort();
                actions
            })
            .collect();
        triples.sort();
        assert_eq!(
            triples,
            vec![
                vec![
                    "authored_extension_event".to_string(),
                    "authored_extension_host_admitted".to_string(),
                    "authored_extension_host_completed".to_string(),
                ],
                vec![
                    "authored_extension_host_admitted".to_string(),
                    "authored_extension_host_completed".to_string(),
                    "authored_extension_ui_prompt".to_string(),
                ],
            ]
        );
        let serialized = serde_json::to_string(&events).unwrap();
        assert!(!serialized.contains("sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY"));
        assert!(serialized.contains("Review build [redacted] now"));
        assert!(serialized.contains("extension.ready/v1"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn admitted_extension_publishes_one_manifest_declared_surface_idempotently(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Surface publish','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-surface-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO agent_runs_stored
                   (id,company_id,task_id,external_system,status,started_at,meta)
               VALUES($1,$2,$3,'extension-surface-test','running',now(),'{}'::jsonb)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();

        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.surface-publisher",
            &[SURFACE_PUBLISH_CAPABILITY],
        )
        .await;
        configure_run_capability_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            SURFACE_PUBLISH_CAPABILITY,
            1,
        )
        .await
        .unwrap();

        let content: hsm_api_contract::surface::SurfaceDraft = serde_json::from_value(json!({
            "schema":hsm_api_contract::surface::SURFACE_SCHEMA_V0,
            "kind":"run_review",
            "title":"Extension review",
            "runId":run_id,
            "taskId":task_id,
            "tree":{"type":"text","key":"summary","text":"Ready"}
        }))
        .unwrap();
        let request = CapabilityRequest::SurfacePublish {
            idempotency_key: "extension-review-v1".into(),
            content,
        };
        let first = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            request.clone(),
        )
        .await
        .unwrap();
        let surface = first
            .surface
            .expect("dispatch returns the published document");
        assert_eq!(
            surface.provenance.kind,
            hsm_api_contract::surface::SurfaceProvenanceKind::Extension
        );
        assert_eq!(surface.content.run_id, Some(run_id));

        let replay = dispatch_governance_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            request,
        )
        .await
        .unwrap();
        assert!(replay.event_id.is_none());
        assert_eq!(replay.surface.unwrap().id, surface.id);

        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_surface_documents WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(surface.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
        let remaining: i64 = sqlx::query_scalar(
            "SELECT remaining FROM company_extension_host_run_quotas WHERE company_id=$1 AND extension_row_id=$2 AND run_id=$3 AND capability=$4",
        )
        .bind(company_id)
        .bind(trusted.id)
        .bind(run_id)
        .bind(SURFACE_PUBLISH_CAPABILITY)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            remaining, 0,
            "idempotent replay does not consume quota twice"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn guarded_http_rejects_ssrf_before_consuming_quota_or_receipting(pool: PgPool) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-http-ssrf') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.http.ssrf",
            &["http:request", "http:origin:https://127.0.0.1"],
        )
        .await;
        configure_run_capability_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            HTTP_CAPABILITY,
            1,
        )
        .await
        .unwrap();

        let result = dispatch_http_request(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Http {
                method: "GET".into(),
                url: "https://127.0.0.1/private".into(),
            },
        )
        .await;
        assert!(matches!(result, Err(ExtensionDispatchError::Refused(_))));
        let remaining: i64 = sqlx::query_scalar(
            "SELECT remaining FROM company_extension_host_run_quotas WHERE company_id=$1 AND extension_row_id=$2 AND run_id=$3 AND capability=$4",
        )
        .bind(company_id)
        .bind(trusted.id)
        .bind(run_id)
        .bind(HTTP_CAPABILITY)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 1, "SSRF refusal must not consume quota");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%'",
        )
        .bind(company_id)
        .bind(trusted.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 0, "SSRF refusal occurs before admission receipt");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn http_origin_grant_quota_and_redacted_receipts_gate_transport(pool: PgPool) {
        let company_id = company(&pool).await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','extension-http-guard') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let origin = "https://api.example.test";
        let trusted = trusted_extension(
            &pool,
            company_id,
            "ext.http.guard",
            &["http:request", "http:origin:https://api.example.test"],
        )
        .await;
        configure_run_capability_quota(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            HTTP_CAPABILITY,
            1,
        )
        .await
        .unwrap();
        let transport_calls = Arc::new(AtomicUsize::new(0));
        let calls = transport_calls.clone();
        let dispatched = dispatch_http_after_guard(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Http {
                method: "GET".into(),
                url: "https://api.example.test/path?secret=RAW_URL_SECRET".into(),
            },
            origin.into(),
            "target-digest".into(),
            move || async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok((200, "RAW_HTTP_BODY".to_string()))
            },
        )
        .await
        .unwrap();
        assert_eq!(dispatched.status, 200);
        assert_eq!(dispatched.response, "RAW_HTTP_BODY");
        assert!(!dispatched.truncated);
        assert_eq!(transport_calls.load(Ordering::SeqCst), 1);

        let calls = transport_calls.clone();
        let exhausted = dispatch_http_after_guard(
            &pool,
            company_id,
            trusted.id,
            trusted.generation_epoch,
            run_id,
            CapabilityRequest::Http {
                method: "GET".into(),
                url: "https://api.example.test/again".into(),
            },
            origin.into(),
            "second-target-digest".into(),
            move || async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok((200, "must-not-run".to_string()))
            },
        )
        .await;
        assert!(exhausted.is_err());
        assert_eq!(transport_calls.load(Ordering::SeqCst), 1);
        let receipts: Vec<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action LIKE 'authored_extension_host_%' ORDER BY created_at",
        )
        .bind(company_id)
        .bind(trusted.id.to_string())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(receipts.len(), 2);
        let ledger = serde_json::to_string(&receipts).unwrap();
        assert!(!ledger.contains("RAW_URL_SECRET"));
        assert!(!ledger.contains("RAW_HTTP_BODY"));
        assert!(ledger.contains("target-digest"));
    }
}
