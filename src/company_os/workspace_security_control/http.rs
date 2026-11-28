use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use company_os_core::workspace_security::MacosDesiredPolicyV1;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::company_os::{db_err, http_ops, no_db, verify_company};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);
const LIMIT: usize = 100;

#[derive(Clone, Copy)]
struct Config {
    enabled: bool,
}

/// This switch exposes an inert control plane. It never enables Mac dispatch.
pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workspace-security",
            get(snapshot),
        )
        .route(
            "/api/company/companies/:company_id/workspace-security/policies",
            post(create_policy),
        )
        .layer(Extension(Config {
            enabled: std::env::var("HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE")
                .ok()
                .as_deref()
                == Some("1"),
        }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePolicy {
    policy: MacosDesiredPolicyV1,
}

async fn refused(
    state: &ConsoleState,
    company: Uuid,
    actor: &str,
    status: StatusCode,
    reason: &str,
) -> ApiError {
    let body = json!({"error":reason,"reason_code":reason});
    crate::company_os::http_worker::record_governance_refusal(
        state,
        company,
        actor,
        "company_mutation_refused",
        "macos_workspace_security",
        company.to_string(),
        status,
        &body,
    )
    .await;
    (status, Json(body))
}

async fn create_policy(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<http_ops::VerifiedMutationAdmission>,
    Extension(config): Extension<Config>,
    request: Result<Json<CreatePolicy>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    if admission.require_company(company).is_err() {
        return Err(refused(
            &state,
            admission.company_id,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "macos_policy_company_mismatch",
        )
        .await);
    }
    if !config.enabled {
        return Err(refused(
            &state,
            company,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "macos_security_control_plane_disabled",
        )
        .await);
    }
    let policy = match request {
        Ok(Json(body)) if body.policy.scope().company_id.as_uuid() == company => body.policy,
        _ => {
            return Err(refused(
                &state,
                company,
                &admission.actor,
                StatusCode::BAD_REQUEST,
                "macos_policy_request_invalid",
            )
            .await)
        }
    };
    verify_company(pool, company).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company)
        .await
        .map_err(|error| db_err("Mac desired policy transaction", error))?;
    let admitted = async {
        http_ops::lock_mutation_authority_tx(
            &mut tx,
            company,
            super::super::work_package_governance::SCOPE_POLICY,
        )
        .await?;
        http_ops::revalidate_mutation_admission_envelope_tx(
            &mut tx,
            &headers,
            &admission,
            super::super::work_package_governance::SCOPE_POLICY,
        )
        .await
    }
    .await;
    let envelope = match admitted {
        Ok(value) => value,
        Err((status, Json(body))) => {
            drop(tx);
            let reason = body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("macos_policy_admission_refused");
            return Err(refused(&state, company, &admission.actor, status, reason).await);
        }
    };
    let digest = policy
        .digest()
        .map_err(|error| db_err("Mac desired policy digest", error))?;
    let encoded = serde_json::to_value(&policy)
        .map_err(|error| db_err("Mac desired policy encoding", error))?;
    let revision = policy.revision_id().as_uuid();
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO company_macos_workspace_policy_revisions(company_id,workspace_id,host_id,revision_id,policy_digest,policy,created_by) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(company_id,revision_id) DO NOTHING RETURNING id"
    ).bind(company).bind(policy.scope().workspace_id.as_uuid()).bind(policy.scope().host_id.as_uuid())
        .bind(revision).bind(digest.as_str()).bind(SqlxJson(encoded)).bind(&envelope.actor)
        .fetch_optional(&mut *tx).await.map_err(|error| db_err("append Mac desired policy",error))?;
    if let Some(id) = inserted {
        use crate::company_os::governance_revisions::{
            GovernanceRevisionEvent, GovernanceRevisionPhase, GOVERNANCE_REVISION_SCHEMA_V1,
        };
        let event = GovernanceRevisionEvent {
            schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
            revision_id: revision,
            company_id: company,
            subject_type: "macos_workspace_policy".into(),
            subject_id: id.to_string(),
            phase: GovernanceRevisionPhase::Candidate,
            actor_principal: envelope.actor,
            content_digest: digest.as_str().into(),
            parent_revision_digest: format!("sha256:{}", "0".repeat(64)),
            evidence_ids: vec![],
            review: None,
            replay_verification: None,
            previous_event_id: None,
            event_digest: String::new(),
        }
        .seal()
        .map_err(|error| db_err("Mac policy provenance", error))?;
        super::super::governance_revisions::append_revision_event_tx(&mut tx, &event)
            .await
            .map_err(|error| db_err("append Mac policy provenance", error))?;
        tx.commit()
            .await
            .map_err(|error| db_err("commit Mac desired policy", error))?;
        return Ok((
            StatusCode::CREATED,
            Json(json!({"policyId":id,"revisionId":revision,
            "policyDigest":digest.as_str(),"runtimeIntegration":"blocked","activationAvailable":false})),
        ));
    }
    let existing: (Uuid,String) = sqlx::query_as("SELECT id,policy_digest FROM company_macos_workspace_policy_revisions WHERE company_id=$1 AND revision_id=$2")
        .bind(company).bind(revision).fetch_one(&mut *tx).await.map_err(|error| db_err("read Mac policy replay",error))?;
    if existing.1 != digest.as_str() {
        drop(tx);
        return Err(refused(
            &state,
            company,
            &admission.actor,
            StatusCode::CONFLICT,
            "macos_policy_revision_conflict",
        )
        .await);
    }
    tx.commit()
        .await
        .map_err(|error| db_err("close Mac policy replay", error))?;
    Ok((
        StatusCode::OK,
        Json(json!({"policyId":existing.0,"revisionId":revision,
        "policyDigest":digest.as_str(),"runtimeIntegration":"blocked","activationAvailable":false})),
    ))
}

async fn snapshot(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(config): Extension<Config>,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    if !config.enabled {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"macos_security_control_plane_disabled"})),
        ));
    }
    verify_company(pool, company).await?;
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company)
        .await
        .map_err(|error| db_err("Mac security snapshot", error))?;
    http_ops::require_company_member_read_principal_tx(&mut tx, company, &headers).await?;
    let policies: Vec<(Uuid,SqlxJson<Value>,DateTime<Utc>,String)> = sqlx::query_as(
        "SELECT id,policy,created_at,policy_digest FROM company_macos_workspace_policy_revisions WHERE company_id=$1 ORDER BY created_at DESC,id DESC LIMIT 101"
    ).bind(company).fetch_all(&mut *tx).await.map_err(|error| db_err("Mac desired policies",error))?;
    let events: Vec<(Uuid,Uuid,String,SqlxJson<Value>,DateTime<Utc>)> = sqlx::query_as(
        "SELECT id,task_id,event_type,payload,created_at FROM task_events WHERE company_id=$1 AND (event_type IN ('workspace_baseline_admitted','workspace_baseline_tool_start','workspace_baseline_tool_complete','workspace_baseline_terminal') OR (event_type='dispatch_refused' AND payload->>'reason' LIKE 'workspace_baseline_%')) ORDER BY created_at DESC,id DESC LIMIT 101"
    ).bind(company).fetch_all(&mut *tx).await.map_err(|error| db_err("Mac diagnostic receipts",error))?;
    tx.rollback()
        .await
        .map_err(|error| db_err("close Mac security snapshot", error))?;
    let truncated = policies.len() > LIMIT || events.len() > LIMIT;
    let mut desired = Vec::new();
    for (id, SqlxJson(body), created, digest) in policies.into_iter().take(LIMIT) {
        let policy: MacosDesiredPolicyV1 = serde_json::from_value(body)
            .map_err(|error| db_err("stored Mac policy invalid", error))?;
        if policy.scope().company_id.as_uuid() != company
            || policy
                .digest()
                .map_err(|error| db_err("stored Mac policy digest", error))?
                .as_str()
                != digest
        {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"macos_policy_integrity_failed"})),
            ));
        }
        desired.push(json!({"policyId":id,"workspaceId":policy.scope().workspace_id,"hostId":policy.scope().host_id,
            "revisionId":policy.revision_id(),"policyDigest":digest,"profileDigest":policy.pins().profile_sha256,
            "proxyDigest":policy.pins().proxy_sha256,"allowedHttpsHosts":policy.allowed_https_hosts(),"httpsPort":443,"createdAt":created}));
    }
    let events: Vec<Value> = events
        .into_iter()
        .take(LIMIT)
        .filter_map(|(id, task, kind, SqlxJson(payload), created)| {
            super::projection::diagnostic_event(id, task, &kind, &payload, created)
        })
        .collect();
    Ok(Json(
        json!({"schema":"company_os.macos_workspace_security_snapshot.v1","companyId":company,
        "platform":"macos","runtimeIntegration":"blocked","activationAvailable":false,
        "gate":{"state":"pending","evidenceRef":null},"desiredPolicies":desired,
        "sync":{"status":"not_connected","acks":[]},"telemetry":{"status":if events.is_empty(){"not_connected"}else{"server_receipts_only"},"events":events},
        "completeness":{"limit":LIMIT,"returned":events.len(),"truncated":truncated}}),
    ))
}
