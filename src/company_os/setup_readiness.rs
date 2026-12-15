//! Company-scoped, evidence-only setup readiness.
//!
//! This projection deliberately refuses to infer readiness from configuration,
//! process startup, global daemon health, or UI state. Every non-API check is
//! backed by fresh, durable company-scoped evidence.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Extension, Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

mod worker_credentials;

#[derive(Default, Deserialize)]
struct ReadinessQuery {
    #[serde(default)]
    live_credentials: bool,
}

pub(crate) const SETUP_READINESS_SCHEMA_V1: &str = "company_os.setup_readiness.v1";
const OBSERVATION_SCHEMA_V1: &str = "company_os.setup_readiness_observation.v1";
const OBSERVATION_ACTION: &str = "setup_readiness_observation_recorded";
const OBSERVATION_SUBJECT_TYPE: &str = "setup_readiness_observation";
const IDEMPOTENCY_SCOPE: &str = "setup_readiness_observation";
const FRESHNESS_MINUTES: i64 = 15;
const MAX_OBSERVATION_AGE_MINUTES: i64 = 5;
const MAX_CLOCK_SKEW_SECONDS: i64 = 60;

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/setup-readiness",
            get(get_setup_readiness),
        )
        .route(
            "/api/company/companies/:company_id/setup-readiness/observations",
            post(record_setup_readiness_observation),
        )
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ObservationKind {
    McpClient,
    DesktopBridge,
}

impl ObservationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::McpClient => "mcp_client",
            Self::DesktopBridge => "desktop_bridge",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ObservationStatus {
    Ready,
    Failed,
}

impl ObservationStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RecordObservationRequest {
    kind: ObservationKind,
    status: ObservationStatus,
    observed_at: DateTime<Utc>,
    idempotency_key: String,
    instance_id: String,
    protocol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CheckStatus {
    Ready,
    Failed,
    Stale,
    NotObserved,
    NotConfigured,
}

impl CheckStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::Stale => "stale",
            Self::NotObserved => "not_observed",
            Self::NotConfigured => "not_configured",
        }
    }
}

#[derive(Clone, Debug)]
struct EvidenceCheck {
    id: &'static str,
    required: bool,
    status: CheckStatus,
    observed_at: Option<DateTime<Utc>>,
    fresh_until: Option<DateTime<Utc>>,
    evidence: Value,
}

impl EvidenceCheck {
    fn projection(&self) -> Value {
        json!({
            "id": self.id,
            "required": self.required,
            "status": self.status.as_str(),
            "observed_at": self.observed_at,
            "fresh_until": self.fresh_until,
            "evidence": self.evidence,
        })
    }
}

#[derive(Clone, Debug)]
struct ModelEvidence {
    observed_at: DateTime<Utc>,
    status: CheckStatus,
    source: &'static str,
    provider: String,
    model: Option<String>,
}

fn validate_safe_field(
    name: &str,
    value: &str,
    max_len: usize,
) -> Result<(), (StatusCode, Json<Value>)> {
    let lower = value.to_ascii_lowercase();
    let secret_shaped = [
        "sk-",
        "sk_",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "akia",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
        || (value.starts_with("eyJ") && value.matches('.').count() == 2);
    let valid = !value.is_empty()
        && value.len() <= max_len
        && value == value.trim()
        && !secret_shaped
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'@' | b'/' | b'-')
        });
    if valid {
        Ok(())
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_setup_readiness_observation",
                "message": format!("{name} must be a bounded, non-secret identifier"),
            })),
        ))
    }
}

fn validate_observation(
    request: &RecordObservationRequest,
    now: DateTime<Utc>,
) -> Result<(), (StatusCode, Json<Value>)> {
    validate_safe_field("idempotency_key", &request.idempotency_key, 256)?;
    validate_safe_field("instance_id", &request.instance_id, 128)?;
    validate_safe_field("protocol", &request.protocol, 64)?;
    for (name, value, max_len) in [
        ("operation", request.operation.as_deref(), 128),
        ("frame_id", request.frame_id.as_deref(), 128),
        ("snapshot_id", request.snapshot_id.as_deref(), 128),
        ("detail_code", request.detail_code.as_deref(), 64),
    ] {
        if let Some(value) = value {
            validate_safe_field(name, value, max_len)?;
        }
    }
    if request.observed_at < now - Duration::minutes(MAX_OBSERVATION_AGE_MINUTES)
        || request.observed_at > now + Duration::seconds(MAX_CLOCK_SKEW_SECONDS)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_setup_readiness_observation_time",
                "message": "observed_at must be within five minutes of server time and no more than one minute in the future",
            })),
        ));
    }
    Ok(())
}

fn observation_request_hash(
    company_id: Uuid,
    request: &RecordObservationRequest,
) -> Result<String, (StatusCode, Json<Value>)> {
    let bytes = serde_json::to_vec(&json!({
        "company_id": company_id,
        "request": request,
    }))
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": format!("setup readiness request hashing failed: {error}")})),
        )
    })?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn newest_model_evidence(
    gateway: Option<ModelEvidence>,
    provider_observation: Option<ModelEvidence>,
) -> Option<ModelEvidence> {
    match (gateway, provider_observation) {
        (Some(gateway), Some(observation)) => {
            if observation.observed_at > gateway.observed_at {
                Some(observation)
            } else {
                Some(gateway)
            }
        }
        (Some(gateway), None) => Some(gateway),
        (None, Some(observation)) => Some(observation),
        (None, None) => None,
    }
}

fn evidence_check(
    id: &'static str,
    required: bool,
    evidence: Option<ModelEvidence>,
    now: DateTime<Utc>,
    absent_status: CheckStatus,
) -> EvidenceCheck {
    let Some(evidence) = evidence else {
        return EvidenceCheck {
            id,
            required,
            status: absent_status,
            observed_at: None,
            fresh_until: None,
            evidence: json!({}),
        };
    };
    let fresh_until = evidence.observed_at + Duration::minutes(FRESHNESS_MINUTES);
    let status = if fresh_until < now {
        CheckStatus::Stale
    } else {
        evidence.status.clone()
    };
    EvidenceCheck {
        id,
        required,
        status,
        observed_at: Some(evidence.observed_at),
        fresh_until: Some(fresh_until),
        evidence: json!({
            "source": evidence.source,
            "provider": evidence.provider,
            "model": evidence.model,
        }),
    }
}

async fn get_setup_readiness(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ReadinessQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("setup readiness begin", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| super::db_err("setup readiness tenant context", error))?;
    // Desktop first run is the only sensitive-read projection that accepts a
    // device-authorized human membership. All other sensitive reads retain
    // the stricter company-agent-only helper.
    super::http_ops::require_company_desktop_read_principal_tx(&mut tx, company_id, &headers)
        .await?;
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| super::db_err("setup readiness clock", error))?;

    let gateway: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT provider,model,created_at
             FROM llm_gateway_events
            WHERE company_id=$1
            ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("setup readiness model gateway evidence", error))?;
    // A newer observation supersedes only that provider. Keep another
    // provider's fresh, usable route ahead of a blocked or unknown account.
    let provider: Option<(String, String, DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT provider_key, health, evidence_as_of
             FROM (
                 SELECT DISTINCT ON (provider_key) provider_key, health, evidence_as_of
                   FROM company_provider_observations
                  WHERE company_id=$1 AND evidence_as_of <= $2
                  ORDER BY provider_key, evidence_as_of DESC, recorded_at DESC, id DESC
             ) AS latest
            ORDER BY (health='healthy' AND evidence_as_of >= $3) DESC,
                     evidence_as_of DESC, provider_key LIMIT 1"#,
    )
    .bind(company_id)
    .bind(now)
    .bind(now - Duration::minutes(FRESHNESS_MINUTES))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("setup readiness provider evidence", error))?;
    let worker: Option<(Uuid, String, DateTime<Utc>, String)> = sqlx::query_as(
        r#"SELECT run.id,run.status,run.finished_at,event.event_type
             FROM agent_runs run
             JOIN LATERAL (
                  SELECT event_type
                    FROM run_execution_events
                   WHERE company_id=run.company_id AND run_id=run.id
                   ORDER BY ts DESC,event_seq DESC LIMIT 1
             ) event ON true
            WHERE run.company_id=$1
              AND run.finished_at IS NOT NULL
              AND run.status IN ('success','error','cancelled')
            ORDER BY run.finished_at DESC,run.id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("setup readiness worker evidence", error))?;
    let observations: Vec<(String, DateTime<Utc>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT DISTINCT ON(subject_id) subject_id,created_at,payload
             FROM governance_events
            WHERE company_id=$1
              AND action=$2
              AND subject_type=$3
              AND subject_id IN ('mcp_client','desktop_bridge')
            ORDER BY subject_id,created_at DESC,id DESC"#,
    )
    .bind(company_id)
    .bind(OBSERVATION_ACTION)
    .bind(OBSERVATION_SUBJECT_TYPE)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| super::db_err("setup readiness client observations", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("setup readiness commit", error))?;

    let gateway = gateway.map(|(provider, model, observed_at)| ModelEvidence {
        observed_at,
        status: CheckStatus::Ready,
        source: "llm_gateway_events",
        provider,
        model: Some(model),
    });
    let provider = provider.and_then(|(provider, health, observed_at)| {
        let status = match health.as_str() {
            "healthy" => CheckStatus::Ready,
            "stressed" | "degraded" | "unavailable" => CheckStatus::Failed,
            "unknown" => CheckStatus::NotObserved,
            _ => return None,
        };
        Some(ModelEvidence {
            observed_at,
            status,
            source: "company_provider_observations",
            provider,
            model: None,
        })
    });

    let mut checks = vec![EvidenceCheck {
        id: "api",
        required: true,
        status: CheckStatus::Ready,
        observed_at: Some(now),
        fresh_until: Some(now + Duration::minutes(FRESHNESS_MINUTES)),
        evidence: json!({"source":"authenticated_database_transaction"}),
    }];
    checks.push(evidence_check(
        "model",
        true,
        newest_model_evidence(gateway, provider),
        now,
        CheckStatus::NotObserved,
    ));
    let worker_evidence = worker.map(|(run_id, status, observed_at, event_type)| ModelEvidence {
        observed_at,
        status: if status == "success" {
            CheckStatus::Ready
        } else {
            CheckStatus::Failed
        },
        source: "agent_runs+run_execution_events",
        provider: run_id.to_string(),
        model: Some(event_type),
    });
    let mut worker_check = evidence_check(
        "worker",
        true,
        worker_evidence,
        now,
        CheckStatus::NotObserved,
    );
    if let Some(object) = worker_check.evidence.as_object_mut() {
        let run_id = object.remove("provider").unwrap_or(Value::Null);
        let last_event_type = object.remove("model").unwrap_or(Value::Null);
        object.insert("run_id".into(), run_id);
        object.insert("last_event_type".into(), last_event_type);
    }
    checks.push(worker_check);

    for (id, required, absent_status) in [
        ("mcp_client", true, CheckStatus::NotObserved),
        ("desktop_bridge", false, CheckStatus::NotConfigured),
    ] {
        let evidence = observations
            .iter()
            .find(|(subject_id, _, _)| subject_id == id)
            .and_then(|(_, receipt_at, payload)| {
                observation_evidence(payload.0.clone(), *receipt_at)
            });
        let mut check = evidence_check(id, required, evidence, now, absent_status);
        check.id = if id == "mcp_client" { "mcp" } else { "desktop" };
        checks.push(check);
    }

    let ready = checks
        .iter()
        .filter(|check| check.required)
        .all(|check| check.status == CheckStatus::Ready);
    let next_actions = checks
        .iter()
        .filter(|check| check.required && check.status != CheckStatus::Ready)
        .map(|check| match check.id {
            "model" => "Run one governed model completion or record fresh provider health evidence",
            "worker" => "Complete one Company OS worker run with durable execution events",
            "mcp" => "Invoke one Company OS MCP tool that completes an API round trip",
            _ => "Restore the authenticated Company OS API and database transaction",
        })
        .collect::<Vec<_>>();

    let mut projection = json!({
        "schema": SETUP_READINESS_SCHEMA_V1,
        "company_id": company_id,
        "observed_at": now,
        "overall": {"status": if ready {"ready"} else {"blocked"}, "ready": ready},
        "checks": checks.iter().map(EvidenceCheck::projection).collect::<Vec<_>>(),
        "next_actions": next_actions,
    });
    // Explicitly opt in to network I/O. The durable setup checks and overall
    // readiness retain their original meaning and are not promoted by key validity.
    if query.live_credentials {
        projection["worker_credentials"] =
            json!(worker_credentials::current_worker_credentials().await);
    }
    Ok(Json(projection))
}

fn observation_evidence(payload: Value, receipt_at: DateTime<Utc>) -> Option<ModelEvidence> {
    let observed_at = payload
        .get("observed_at")
        .and_then(Value::as_str)
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
        .unwrap_or(receipt_at);
    let status = match payload.get("status").and_then(Value::as_str) {
        Some("ready") => CheckStatus::Ready,
        Some("failed") => CheckStatus::Failed,
        _ => return None,
    };
    Some(ModelEvidence {
        observed_at,
        status,
        source: "governance_events",
        provider: payload
            .get("protocol")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        model: payload
            .get("operation")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

async fn record_setup_readiness_observation(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(request): Json<RecordObservationRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(super::no_db());
    };
    admission.require_company(company_id)?;
    let request_hash = observation_request_hash(company_id, &request)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("setup readiness observation begin", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| super::db_err("setup readiness observation clock", error))?;
    validate_observation(&request, now)?;

    let inserted = sqlx::query_scalar::<_, bool>(
        r#"INSERT INTO request_idempotency(company_id,scope,idempotency_key,request_hash)
           VALUES($1,$2,$3,$4)
           ON CONFLICT(company_id,scope,idempotency_key) DO NOTHING
           RETURNING true"#,
    )
    .bind(company_id)
    .bind(IDEMPOTENCY_SCOPE)
    .bind(&request.idempotency_key)
    .bind(&request_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("setup readiness observation idempotency", error))?;
    if inserted.is_none() {
        let existing_hash: Option<String> = sqlx::query_scalar(
            "SELECT request_hash FROM request_idempotency WHERE company_id=$1 AND scope=$2 AND idempotency_key=$3",
        )
        .bind(company_id)
        .bind(IDEMPOTENCY_SCOPE)
        .bind(&request.idempotency_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| super::db_err("setup readiness observation idempotency lookup", error))?;
        if existing_hash.as_deref() != Some(request_hash.as_str()) {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "setup_readiness_observation_idempotency_conflict",
                    "message": "idempotency key was already used for a different observation",
                })),
            ));
        }
        let receipt_id: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT id FROM governance_events
                WHERE company_id=$1 AND action=$2 AND subject_type=$3
                  AND subject_id=$4 AND payload->>'idempotency_key'=$5
                ORDER BY created_at DESC,id DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(OBSERVATION_ACTION)
        .bind(OBSERVATION_SUBJECT_TYPE)
        .bind(request.kind.as_str())
        .bind(&request.idempotency_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| super::db_err("setup readiness observation replay", error))?;
        let Some(receipt_id) = receipt_id else {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"setup_readiness_observation_receipt_missing"})),
            ));
        };
        tx.commit()
            .await
            .map_err(|error| super::db_err("setup readiness observation replay commit", error))?;
        return Ok(Json(json!({
            "schema": OBSERVATION_SCHEMA_V1,
            "accepted": true,
            "replayed": true,
            "receipt_id": receipt_id,
            "kind": request.kind.as_str(),
            "status": request.status.as_str(),
        })));
    }

    let fresh_until = request.observed_at + Duration::minutes(FRESHNESS_MINUTES);
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        OBSERVATION_ACTION,
        OBSERVATION_SUBJECT_TYPE,
        request.kind.as_str(),
        json!({
            "schema": OBSERVATION_SCHEMA_V1,
            "kind": request.kind.as_str(),
            "status": request.status.as_str(),
            "observed_at": request.observed_at,
            "fresh_until": fresh_until,
            "idempotency_key": request.idempotency_key,
            "request_hash": request_hash,
            "instance_id": request.instance_id,
            "protocol": request.protocol,
            "operation": request.operation,
            "frame_id": request.frame_id,
            "snapshot_id": request.snapshot_id,
            "detail_code": request.detail_code,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("setup readiness observation commit", error))?;

    Ok(Json(json!({
        "schema": OBSERVATION_SCHEMA_V1,
        "accepted": true,
        "replayed": false,
        "receipt_id": receipt_id,
        "kind": request.kind.as_str(),
        "status": request.status.as_str(),
        "observed_at": request.observed_at,
        "fresh_until": fresh_until,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    fn evidence(at: DateTime<Utc>, status: CheckStatus, source: &'static str) -> ModelEvidence {
        ModelEvidence {
            observed_at: at,
            status,
            source,
            provider: "provider".into(),
            model: None,
        }
    }

    async fn company_with_owner(pool: &sqlx::PgPool, slug: &str) -> (Uuid, String) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(format!("Setup readiness {slug}"))
        .fetch_one(pool)
        .await
        .unwrap();
        let principal = format!("{slug}-owner");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(&principal)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_{slug}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(&principal)
        .bind(super::super::work_package_governance::hash_principal_token(
            &token,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        (company_id, token)
    }

    async fn device_authorized_human_token(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        slug: &str,
    ) -> (String, String) {
        let owner_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND role='owner' LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let human_id: Uuid = sqlx::query_scalar(
            "INSERT INTO human_identities(display_name) VALUES($1) RETURNING id",
        )
        .bind(format!("{slug} desktop human"))
        .fetch_one(pool)
        .await
        .unwrap();
        let device_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
               VALUES($1,$2,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$3) RETURNING id"#,
        )
        .bind(human_id)
        .bind(format!("{slug} desktop"))
        .bind(super::super::work_package_governance::hash_principal_token(
            &format!("{slug}-device"),
        ))
        .fetch_one(pool)
        .await
        .unwrap();
        let membership_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_human_memberships(
                    company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
                ) VALUES($1,$2,'member','company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(human_id)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let authorization_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_device_authorizations(
                    company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source
                ) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device_id)
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_{slug}_human");
        let principal = format!("human-membership:{membership_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(
                    company_id,principal,token_hash,status,expires_at,created_by,
                    principal_kind,principal_id,device_authorization_id,authorization_version
                ) VALUES($1,$2,$3,'active',clock_timestamp()+interval '15 minutes',
                    'test','human_membership',$4,$5,1)"#,
        )
        .bind(company_id)
        .bind(&principal)
        .bind(super::super::work_package_governance::hash_principal_token(
            &token,
        ))
        .bind(membership_id)
        .bind(authorization_id)
        .execute(pool)
        .await
        .unwrap();
        (token, principal)
    }

    #[test]
    fn newer_provider_failure_overrides_gateway_success() {
        let now = Utc::now();
        let selected = newest_model_evidence(
            Some(evidence(
                now - Duration::minutes(2),
                CheckStatus::Ready,
                "llm_gateway_events",
            )),
            Some(evidence(
                now - Duration::minutes(1),
                CheckStatus::Failed,
                "company_provider_observations",
            )),
        )
        .expect("newest evidence");
        assert_eq!(selected.status, CheckStatus::Failed);
        assert_eq!(selected.source, "company_provider_observations");
    }

    #[test]
    fn stale_success_is_not_ready() {
        let now = Utc::now();
        let check = evidence_check(
            "model",
            true,
            Some(evidence(
                now - Duration::minutes(16),
                CheckStatus::Ready,
                "llm_gateway_events",
            )),
            now,
            CheckStatus::NotObserved,
        );
        assert_eq!(check.status, CheckStatus::Stale);
    }

    #[test]
    fn closed_observation_fields_reject_secret_shaped_values() {
        assert!(validate_safe_field("instance_id", "host-01", 128).is_ok());
        assert!(validate_safe_field("instance_id", "Bearer secret value", 128).is_err());
        assert!(validate_safe_field("instance_id", "line\nbreak", 128).is_err());
        assert!(validate_safe_field("instance_id", "sk-or-v1-deadbeef", 128).is_err());
        assert!(validate_safe_field("instance_id", "ghp_deadbeef", 128).is_err());
    }

    #[test]
    fn observation_time_must_be_near_server_time() {
        let now = Utc::now();
        let request = RecordObservationRequest {
            kind: ObservationKind::McpClient,
            status: ObservationStatus::Ready,
            observed_at: now - Duration::minutes(6),
            idempotency_key: "invocation-1".into(),
            instance_id: "instance-1".into(),
            protocol: "mcp_stdio".into(),
            operation: Some("company_os_health".into()),
            frame_id: None,
            snapshot_id: None,
            detail_code: None,
        };
        assert!(validate_observation(&request, now).is_err());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn projection_uses_durable_model_evidence_and_keeps_optional_desktop_unconfigured(
        pool: sqlx::PgPool,
    ) {
        let (company_id, token) = company_with_owner(&pool, "setup-readiness-projection").await;
        sqlx::query(
            "INSERT INTO llm_gateway_events(company_id,run_id,provider,model) VALUES($1,$2,'openrouter','test/model')",
        )
        .bind(company_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();

        let response = router()
            .with_state(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-setup-readiness-projection"),
                Some(pool),
            ))
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/company/companies/{company_id}/setup-readiness"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        let checks = body["checks"].as_array().unwrap();
        let status = |id: &str| {
            checks
                .iter()
                .find(|check| check["id"].as_str() == Some(id))
                .and_then(|check| check["status"].as_str())
                .unwrap()
        };
        assert_eq!(status("api"), "ready");
        assert_eq!(status("model"), "ready");
        assert_eq!(status("worker"), "not_observed");
        assert_eq!(status("mcp"), "not_observed");
        assert_eq!(status("desktop"), "not_configured");
        assert_eq!(body["overall"]["ready"], false);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_setup_readiness_accepts_only_device_authorized_human_reads(
        pool: sqlx::PgPool,
    ) {
        let (company_id, _) = company_with_owner(&pool, "setup-readiness-human-desktop").await;
        let (token, principal) =
            device_authorized_human_token(&pool, company_id, "setup-readiness-human-desktop").await;

        let response = router()
            .with_state(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-setup-readiness-human-desktop"),
                Some(pool.clone()),
            ))
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/company/companies/{company_id}/setup-readiness"
                    ))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        &token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let error = super::super::http_ops::require_company_read_principal_tx(
            &mut tx, company_id, &headers,
        )
        .await
        .expect_err("generic sensitive reads must remain company-agent only");
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        tx.rollback().await.unwrap();

        let mut desktop_tx = pool.begin().await.unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *desktop_tx)
            .await
            .unwrap();
        assert_eq!(
            super::super::http_ops::require_company_desktop_read_principal_tx(
                &mut desktop_tx,
                company_id,
                &headers,
            )
            .await
            .unwrap(),
            principal
        );
        desktop_tx.commit().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn observation_replay_returns_one_immutable_receipt(pool: sqlx::PgPool) {
        let (company_id, token) = company_with_owner(&pool, "setup-readiness-observation").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-setup-readiness-observation"),
            Some(pool.clone()),
        );
        let observed_at = Utc::now().to_rfc3339();
        let body = json!({
            "kind": "mcp_client",
            "status": "ready",
            "observed_at": observed_at,
            "idempotency_key": "mcp-invocation-1",
            "instance_id": "00000000-0000-0000-0000-000000000001",
            "protocol": "mcp_stdio",
            "operation": "company_os_health"
        });
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "setup-readiness-observation-owner".into(),
            platform_authority: false,
        };

        async fn post_observation(
            state: ConsoleState,
            admission: super::super::http_api::VerifiedMutationAdmission,
            company_id: Uuid,
            token: &str,
            body: &Value,
        ) -> (StatusCode, Value) {
            let response = router()
                .layer(Extension(admission))
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!(
                            "/api/company/companies/{company_id}/setup-readiness/observations"
                        ))
                        .header("content-type", "application/json")
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, serde_json::from_slice(&body).unwrap())
        }

        let (first_status, first) =
            post_observation(state.clone(), admission.clone(), company_id, &token, &body).await;
        let (replay_status, replay) =
            post_observation(state, admission, company_id, &token, &body).await;
        assert_eq!(first_status, StatusCode::OK);
        assert_eq!(replay_status, StatusCode::OK);
        assert_eq!(first["replayed"], false);
        assert_eq!(replay["replayed"], true);
        assert_eq!(first["receipt_id"], replay["receipt_id"]);
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id='mcp_client'",
        )
        .bind(company_id)
        .bind(OBSERVATION_ACTION)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipt_count, 1);
    }
}
