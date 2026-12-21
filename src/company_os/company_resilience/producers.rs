//! Authoritative, append-only producers for resilience evidence.
//!
//! These producers observe existing owner ledgers. They do not own threshold
//! values and cannot alter admission, policy, tasks, runs, or provider routing.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, Method, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::company_os::run_capability_actions::{
    record_bound_mcp_refusal, validate_live_grant_tx, RUN_CAPABILITY_GRANT_HEADER,
    RUN_CAPABILITY_SIGNATURE_HEADER,
};
use crate::console::ConsoleState;

use super::{thresholds, ApiError};

mod output_lineage;
pub(crate) use output_lineage::reconcile_output_lineage;

pub(crate) async fn reconcile_attractor_measurements(
    pool: &PgPool,
    company_limit: i64,
) -> Result<u64, sqlx::Error> {
    super::attractor::reconcile_measurements(pool, company_limit).await
}

pub(crate) async fn reconcile_overshoot_observations(
    pool: &PgPool,
    company_limit: i64,
) -> Result<u64, sqlx::Error> {
    super::detector::reconcile_overshoot_observations(pool, company_limit).await
}

const PROVIDER_PRODUCER: &str = "company_os_provider_broker";
const PROVIDER_READINESS_SCHEMA: &str = "hsm.company_os.provider_readiness.v1";

async fn reconcile_company(pool: &PgPool, company_id: Uuid) -> Result<u64, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.company-resilience-thresholds.v1'),hashtext($1::text))",
    )
    .bind(company_id)
    .execute(&mut *tx)
    .await?;
    let snapshot_id = Uuid::new_v4();
    let active = thresholds::load(&mut tx, company_id).await?;
    let mut appended = 0;
    for threshold in &active {
        appended += u64::from(
            thresholds::append_observation(&mut tx, company_id, snapshot_id, threshold).await?,
        );
    }
    tx.commit().await?;
    Ok(appended)
}

pub(crate) async fn reconcile_threshold_crossings(
    pool: &PgPool,
    company_limit: i64,
) -> Result<u64, sqlx::Error> {
    if !(1..=1_000).contains(&company_limit) {
        return Err(sqlx::Error::Protocol(
            "resilience threshold company limit must be between 1 and 1000".into(),
        ));
    }
    let company_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM companies ORDER BY id LIMIT $1")
            .bind(company_limit)
            .fetch_all(pool)
            .await?;
    let mut appended = 0;
    for company_id in company_ids {
        // A single company's error must not abort threshold reconciliation
        // for every company ordered after it on this tick; log with the
        // company id and keep reconciling the rest of the batch.
        match reconcile_company(pool, company_id).await {
            Ok(count) => appended += count,
            Err(error) => tracing::warn!(
                target: "hsm.company_resilience",
                %company_id,
                %error,
                "threshold crossing reconciliation failed for company"
            ),
        }
    }
    Ok(appended)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderReadinessReport {
    schema: String,
    harness: String,
    model: String,
    status: String,
    message: String,
    retry_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProviderObservationBody {
    run_id: Uuid,
    evidence_as_of: DateTime<Utc>,
    report: ProviderReadinessReport,
}

#[derive(Debug, FromRow)]
struct ProviderRunAuthority {
    status: String,
    provider: Option<String>,
    model: Option<String>,
    grant: SqlxJson<Value>,
}

fn provider_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({"error":message.into()})))
}

fn provider_database_error(context: &'static str, error: sqlx::Error) -> ApiError {
    #[cfg(test)]
    eprintln!("{context}: {error:?}");
    crate::company_os::db_err(context, error)
}

fn validate_provider_report(
    body: &ProviderObservationBody,
    authority: &ProviderRunAuthority,
    company_id: Uuid,
    actor: &str,
    database_time: DateTime<Utc>,
) -> Result<(&'static str, String), ApiError> {
    if authority.status != "running" {
        return Err(provider_error(
            StatusCode::CONFLICT,
            "provider observation requires an active admitted run",
        ));
    }
    let provider = authority
        .provider
        .as_deref()
        .ok_or_else(|| provider_error(StatusCode::CONFLICT, "run provider is missing"))?;
    let model = authority
        .model
        .as_deref()
        .ok_or_else(|| provider_error(StatusCode::CONFLICT, "run model is missing"))?;
    let grant = &authority.grant.0;
    if body.report.schema != PROVIDER_READINESS_SCHEMA
        || body.report.harness != provider
        || body.report.model != model
        || grant
            .get("company_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            != Some(company_id)
        || grant
            .get("run_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            != Some(body.run_id)
        || grant.get("principal").and_then(Value::as_str) != Some(actor)
        || grant.get("provider").and_then(Value::as_str) != Some(provider)
        || grant.get("model").and_then(Value::as_str) != Some(model)
    {
        return Err(provider_error(
            StatusCode::CONFLICT,
            "provider observation contradicts the immutable run capability grant",
        ));
    }
    if body.evidence_as_of > database_time + chrono::Duration::seconds(30)
        || body.evidence_as_of < database_time - chrono::Duration::minutes(15)
    {
        return Err(provider_error(
            StatusCode::BAD_REQUEST,
            "provider observation evidence time is outside the admitted freshness window",
        ));
    }
    if body.report.message.trim().is_empty() || body.report.message.chars().count() > 500 {
        return Err(provider_error(
            StatusCode::BAD_REQUEST,
            "provider readiness message must contain 1..500 characters",
        ));
    }
    let health = match body.report.status.as_str() {
        "ready" => "healthy",
        "quota_exhausted" | "login_required" => "unavailable",
        "unknown" => "unknown",
        _ => {
            return Err(provider_error(
                StatusCode::BAD_REQUEST,
                "provider readiness status is unsupported",
            ));
        }
    };
    let grant_id = grant
        .get("grant_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            provider_error(
                StatusCode::CONFLICT,
                "run capability grant identity is missing",
            )
        })?;
    Ok((health, grant_id.to_string()))
}

async fn record_provider_observation(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: ProviderObservationBody,
) -> Result<Value, ApiError> {
    let authority = sqlx::query_as::<_, ProviderRunAuthority>(
        r#"SELECT run.status,run.meta->>'provider' AS provider,run.meta->>'model' AS model,
                  grant_event.payload AS grant
             FROM agent_runs run
             JOIN LATERAL (
                 SELECT event.payload
                   FROM governance_events event
                  WHERE event.company_id=run.company_id
                    AND event.action='run_capability_grant_issued'
                    AND event.subject_type='agent_run'
                    AND event.subject_id=run.id::text
                  ORDER BY event.created_at DESC,event.id DESC
                  LIMIT 1
             ) grant_event ON true
            WHERE run.company_id=$1 AND run.id=$2
            FOR UPDATE OF run"#,
    )
    .bind(company_id)
    .bind(body.run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| provider_database_error("load provider run authority", error))?
    .ok_or_else(|| provider_error(StatusCode::NOT_FOUND, "admitted provider run not found"))?;
    let database_time: DateTime<Utc> = sqlx::query_scalar("SELECT transaction_timestamp()")
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| provider_database_error("read provider evidence time", error))?;
    let (health, grant_id) =
        validate_provider_report(&body, &authority, company_id, actor, database_time)?;
    let idempotency_key = format!("provider-readiness:{grant_id}");
    let request_payload = json!({"actor":actor,"request":body});
    if let Some((snapshot_id, stored)) = sqlx::query_as::<_, (Uuid, SqlxJson<Value>)>(
        "SELECT snapshot_id,request_payload FROM company_provider_observation_snapshots WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(&idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| provider_database_error("replay provider observation", error))?
    {
        if stored.0 != request_payload {
            return Err(provider_error(
                StatusCode::CONFLICT,
                "provider grant is already bound to different readiness evidence",
            ));
        }
        return Ok(json!({
            "snapshotId":snapshot_id,
            "runId":body.run_id,
            "grantId":grant_id,
            "health":health,
            "idempotent":true
        }));
    }
    let snapshot_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO company_provider_observation_snapshots(
             snapshot_id,company_id,evidence_as_of,expected_provider_count,source,actor,
             idempotency_key,request_payload
           ) VALUES($1,$2,$3,1,$4,$5,$6,$7)"#,
    )
    .bind(snapshot_id)
    .bind(company_id)
    .bind(body.evidence_as_of)
    .bind(PROVIDER_PRODUCER)
    .bind(actor)
    .bind(&idempotency_key)
    .bind(SqlxJson(request_payload))
    .execute(&mut **tx)
    .await
    .map_err(|error| provider_database_error("insert provider snapshot", error))?;
    sqlx::query(
        r#"INSERT INTO company_provider_observations(
             company_id,snapshot_id,provider_key,health,quota,source,details,
             evidence_as_of,actor,idempotency_key
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)"#,
    )
    .bind(company_id)
    .bind(snapshot_id)
    .bind(&body.report.harness)
    .bind(health)
    .bind(SqlxJson(json!({
        "status":body.report.status,
        "retryAt":body.report.retry_at,
        "timeCoherent":true
    })))
    .bind(PROVIDER_PRODUCER)
    .bind(SqlxJson(json!({
        "runId":body.run_id,
        "model":body.report.model,
        "message":body.report.message,
        "grantId":grant_id
    })))
    .bind(body.evidence_as_of)
    .bind(actor)
    .bind(format!("{idempotency_key}:{}", body.report.harness))
    .execute(&mut **tx)
    .await
    .map_err(|error| provider_database_error("insert provider observation", error))?;
    Ok(json!({
        "snapshotId":snapshot_id,
        "runId":body.run_id,
        "grantId":grant_id,
        "health":health,
        "idempotent":false
    }))
}

/// The broker has only its run grant. Keep the ordinary principal-token route
/// separate and share the same observation validation, ledger and response.
pub(crate) async fn post_grant_bound_observation(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ProviderObservationBody>,
) -> Result<Json<Value>, ApiError> {
    let result = record_grant_evidence(&state, company_id, run_id, &headers, body).await;
    if let Err((status, Json(detail))) = &result {
        let path = format!(
            "/api/company/companies/{company_id}/agent-runs/{run_id}/capability-actions/provider-evidence"
        );
        let reason = detail["error"]
            .as_str()
            .filter(|code| code.starts_with("run_capability_"))
            .unwrap_or("run_capability_provider_evidence_invalid");
        record_bound_mcp_refusal(
            &state,
            &headers,
            &Method::POST,
            &path,
            *status,
            &json!({"error":reason}),
        )
        .await;
    }
    result
}

async fn record_grant_evidence(
    state: &ConsoleState,
    company_id: Uuid,
    run_id: Uuid,
    headers: &HeaderMap,
    body: ProviderObservationBody,
) -> Result<Json<Value>, ApiError> {
    let field = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                provider_error(
                    StatusCode::UNAUTHORIZED,
                    "run_capability_http_binding_missing",
                )
            })
    };
    let payload = field(RUN_CAPABILITY_GRANT_HEADER)?;
    let signature = field(RUN_CAPABILITY_SIGNATURE_HEADER)?;
    let pool = state
        .company_db
        .as_ref()
        .ok_or_else(crate::company_os::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| provider_database_error("begin grant provider observation", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let claims =
        validate_live_grant_tx(&mut tx, company_id, run_id, payload, signature, true).await?;
    if !claims
        .scopes
        .iter()
        .any(|scope| scope == "company_os:provider_evidence")
    {
        return Err(provider_error(
            StatusCode::FORBIDDEN,
            "run_capability_http_scope",
        ));
    }
    if body.run_id != run_id
        || body.report.harness != claims.provider
        || body.report.model != claims.model
    {
        return Err(provider_error(
            StatusCode::CONFLICT,
            "run_capability_identity_mismatch",
        ));
    }
    let governance = json!({
        "grant_id":claims.grant_id, "run_id":run_id,
        "principal":claims.principal, "scope":"company_os:provider_evidence"
    });
    commit_observation(
        tx,
        company_id,
        &claims.principal,
        body,
        &governance,
        Some(claims.grant_id),
    )
    .await
}

async fn post_provider_observation(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ProviderObservationBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(crate::company_os::no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| crate::company_os::db_err("begin provider observation", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        crate::company_os::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    commit_observation(tx, company_id, &actor, body, &governance, None).await
}

async fn commit_observation(
    mut tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    body: ProviderObservationBody,
    governance: &Value,
    grant_id: Option<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let record = record_provider_observation(&mut tx, company_id, actor, body).await?;
    // A renewed grant must not receive evidence from the previous grant.
    if grant_id.is_some_and(|id| record["grantId"] != json!(id)) {
        return Err(provider_error(
            StatusCode::CONFLICT,
            "run_capability_issuance_mismatch",
        ));
    }
    crate::company_os::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        actor,
        "provider_observation_snapshot_recorded",
        "company_provider_observation_snapshot",
        record["snapshotId"].as_str().unwrap_or_default(),
        record.clone(),
        governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| crate::company_os::db_err("commit provider observation", error))?;
    Ok(Json(json!({
        "ok":true,
        "record":record,
        "executionAuthorityCreated":false
    })))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/intelligence/resilience/provider-observations",
        post(post_provider_observation),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn canonical_policy_thresholds_emit_only_initial_and_side_change_events(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Threshold producer')",
        )
        .bind(company_id)
        .bind(format!("threshold-producer-{company_id}"))
        .execute(&pool)
        .await
        .expect("insert company");
        sqlx::query("INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'Work',1)")
            .bind(task_id)
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("insert task");
        sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,1,1)")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("insert policy");

        assert_eq!(reconcile_threshold_crossings(&pool, 10).await.unwrap(), 2);
        assert_eq!(reconcile_threshold_crossings(&pool, 10).await.unwrap(), 0);
        sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,external_run_id,external_system,status,meta) VALUES($1,$2,'threshold-run','hsm','running','{}')",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("insert occupied canonical run");
        sqlx::query(
            "INSERT INTO spend_events(company_id,task_id,kind,amount,unit) VALUES($1,$2,'llm',2,'usd')",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("insert spend above budget");

        assert_eq!(reconcile_threshold_crossings(&pool, 10).await.unwrap(), 2);
        assert_eq!(reconcile_threshold_crossings(&pool, 10).await.unwrap(), 0);
        let crossings: Vec<String> = sqlx::query_scalar(
            "SELECT crossing FROM company_threshold_crossing_events WHERE company_id=$1 ORDER BY recorded_at,id",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .expect("read threshold history");
        assert_eq!(
            crossings.iter().filter(|value| *value == "exited").count(),
            2
        );
        assert_eq!(
            crossings
                .iter()
                .filter(|value| *value == "crossed_up")
                .count(),
            2
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn broker_readiness_is_bound_to_the_immutable_run_grant(pool: PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let grant_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO companies(id,slug,display_name) VALUES($1,$2,'Provider evidence')",
        )
        .bind(company_id)
        .bind(format!("provider-evidence-{company_id}"))
        .execute(&pool)
        .await
        .expect("insert company");
        sqlx::query(
            "INSERT INTO tasks(id,company_id,title,display_number) VALUES($1,$2,'Provider work',1)",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("insert task");
        sqlx::query(
            r#"INSERT INTO agent_runs(id,company_id,task_id,external_run_id,external_system,status,meta)
               VALUES($1,$2,$3,'provider-evidence-run','zeron-desktop','running',$4)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(json!({
            "provider":"omp",
            "model":"anthropic/claude-opus-5",
            "task_lifecycle_authority":"none"
        })))
        .execute(&pool)
        .await
        .expect("insert admitted run");
        sqlx::query(
            r#"INSERT INTO governance_events(
                 company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'owner','run_capability_grant_issued','agent_run',$2,$3,'info','system')"#,
        )
        .bind(company_id)
        .bind(run_id.to_string())
        .bind(SqlxJson(json!({
            "grant_id":grant_id,
            "company_id":company_id,
            "run_id":run_id,
            "principal":"owner",
            "provider":"omp",
            "model":"anthropic/claude-opus-5"
        })))
        .execute(&pool)
        .await
        .expect("insert immutable run grant receipt");
        let body = ProviderObservationBody {
            run_id,
            evidence_as_of: Utc::now() - chrono::Duration::seconds(1),
            report: ProviderReadinessReport {
                schema: PROVIDER_READINESS_SCHEMA.into(),
                harness: "omp".into(),
                model: "anthropic/claude-opus-5".into(),
                status: "quota_exhausted".into(),
                message: "Claude subscription usage is exhausted".into(),
                retry_at: Some("2026-08-25T04:00:00+00:00".into()),
            },
        };
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("begin provider evidence transaction");
        let recorded = record_provider_observation(&mut tx, company_id, "owner", body.clone())
            .await
            .expect("record grant-bound provider evidence");
        assert_eq!(recorded["health"], "unavailable");
        assert_eq!(recorded["idempotent"], false);
        let replay = record_provider_observation(&mut tx, company_id, "owner", body.clone())
            .await
            .expect("replay exact grant-bound provider evidence");
        assert_eq!(replay["idempotent"], true);
        let wrong_actor = record_provider_observation(&mut tx, company_id, "other", body)
            .await
            .expect_err("a different principal cannot claim the grant evidence");
        assert_eq!(wrong_actor.0, StatusCode::CONFLICT);
        tx.commit().await.expect("commit provider evidence");

        let stored: (i64, i64, String, String) = sqlx::query_as(
            r#"SELECT
                 (SELECT count(*) FROM company_provider_observation_snapshots WHERE company_id=$1),
                 (SELECT count(*) FROM company_provider_observations WHERE company_id=$1),
                 (SELECT health FROM company_provider_observations WHERE company_id=$1),
                 (SELECT quota->>'status' FROM company_provider_observations WHERE company_id=$1)"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("read durable provider evidence");
        assert_eq!(
            stored,
            (1, 1, "unavailable".into(), "quota_exhausted".into())
        );
    }
}
