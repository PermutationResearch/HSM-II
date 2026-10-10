//! Trace-to-skill promotion bridge.
//!
//! A trace can propose a skill and optional memory row, but the proposal is
//! inert after verification and review. A separate activation binds held-out
//! and bounded-canary evidence before creating a catalog skill or memory.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{
    no_db,
    work_package_governance::{
        delegation_enforced_tx, governance_context_tx, redact_secret_text, redact_value,
        resolve_principal_tx, with_governance, SCOPE_TRACE_PROMOTION,
    },
};

async fn trace_governance_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    auth: Option<&Value>,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let governance = governance_context_tx(tx, company_id, actor, SCOPE_TRACE_PROMOTION, auth)
        .await
        .map_err(db_err)?;
    let unscoped = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(db_err)?
        && unscoped
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "delegation required for trace promotion",
                "scope": SCOPE_TRACE_PROMOTION,
            })),
        ));
    }
    Ok(governance)
}

async fn trace_mutation_guard_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
    default_actor: &str,
) -> Result<(String, Option<Value>, Value), (StatusCode, Json<Value>)> {
    super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_TRACE_PROMOTION).await?;
    let (actor, auth) =
        resolve_principal_tx(tx, company_id, headers, claimed_actor, default_actor).await?;
    let governance = trace_governance_tx(tx, company_id, &actor, auth.as_ref()).await?;
    Ok((actor, auth, governance))
}

async fn trace_human_approval_guard_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
) -> Result<(String, Option<Value>, Value), (StatusCode, Json<Value>)> {
    super::http_api::lock_mutation_authority_tx(
        tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::require_human_approval_principal_tx(
        tx,
        company_id,
        headers,
        claimed_actor,
    )
    .await?;
    Ok((actor, Some(governance.clone()), governance))
}

async fn trace_rerun_admission_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    claimed_actor: &str,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    super::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_TRACE_PROMOTION).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        tx,
        headers,
        admission,
        SCOPE_TRACE_PROMOTION,
    )
    .await?;
    if governance.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"error":"authenticated principal token required to re-run a trace promotion"}),
            ),
        ));
    }
    if claimed_actor != "operator" && claimed_actor != actor {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "actor does not match authenticated principal" })),
        ));
    }
    Ok((actor, governance))
}

mod lifecycle;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions",
            get(list_trace_skill_promotions),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/reflex-queue",
            get(list_reflex_queue),
        )
        .route(
            "/api/company/companies/:company_id/traces/:trace_id/skill-proposals",
            post(create_trace_skill_proposal),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/:promotion_id/re-run",
            post(re_run_trace_skill_promotion),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/:promotion_id/verify",
            post(verify_trace_skill_promotion),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/:promotion_id/review",
            post(lifecycle::review_trace_skill_promotion),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/:promotion_id/activate",
            post(activate_trace_skill_promotion),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/:promotion_id/monitor",
            post(lifecycle::monitor_trace_skill_promotion),
        )
        .route(
            "/api/company/companies/:company_id/trace-skill-promotions/:promotion_id/rollback",
            post(lifecycle::rollback_trace_skill_promotion),
        )
}

#[derive(Deserialize)]
struct CreateTraceSkillProposalBody {
    skill_slug: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    memory_title: Option<String>,
    #[serde(default)]
    memory_body: Option<String>,
    #[serde(default)]
    memory_tags: Vec<String>,
    #[serde(default)]
    proposed_by: Option<String>,
}

#[derive(Deserialize)]
struct VerifyTraceSkillPromotionBody {
    decision: String,
    #[serde(default)]
    verifier: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    require_re_run_success: Option<bool>,
    /// Passed eval run for this exact skill slug and proposed-body digest.
    #[serde(default)]
    regression_eval_run_id: Option<Uuid>,
}

#[derive(Deserialize)]
struct ReRunTraceSkillPromotionBody {
    task_id: Uuid,
    #[serde(default)]
    skill_slug: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum TraceRerunClaim {
    Claimed,
    AlreadyClaimed,
    InProgress(Uuid),
    SourceTracePending,
    NotProposed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TraceRerunDispatchRefusal {
    Reused,
    ReuseNotDisclaimed,
    NotStarted,
    InvalidRunId,
}

impl TraceRerunDispatchRefusal {
    fn code(self) -> &'static str {
        match self {
            Self::Reused => "dispatch_reused",
            Self::ReuseNotDisclaimed => "dispatch_reuse_not_disclaimed",
            Self::NotStarted => "dispatch_not_started",
            Self::InvalidRunId => "dispatch_run_id_invalid",
        }
    }
}

fn validate_trace_rerun_dispatch(launch: &Value) -> Result<Uuid, TraceRerunDispatchRefusal> {
    match launch.get("reused").and_then(Value::as_bool) {
        Some(true) => return Err(TraceRerunDispatchRefusal::Reused),
        Some(false) => {}
        None => return Err(TraceRerunDispatchRefusal::ReuseNotDisclaimed),
    }
    if launch.get("started").and_then(Value::as_bool) != Some(true) {
        return Err(TraceRerunDispatchRefusal::NotStarted);
    }
    launch
        .get("run_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or(TraceRerunDispatchRefusal::InvalidRunId)
}

const TRACE_RERUN_LAUNCH_LEASE_MINUTES: i64 = 10;

fn skill_body_digest(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}
const TRACE_RERUN_EXECUTION_LEASE_HOURS: i64 = 24;

async fn trace_rerun_task_is_active_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    claimed_at: chrono::DateTime<chrono::Utc>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM agent_runs
             WHERE company_id=$1 AND task_id=$2
               AND status='running' AND finished_at IS NULL
               AND started_at >= $3
               AND started_at > now()-($4::bigint * interval '1 hour')
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(claimed_at)
    .bind(TRACE_RERUN_EXECUTION_LEASE_HOURS)
    .fetch_one(&mut **tx)
    .await
}

async fn claim_trace_rerun_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    promotion_id: Uuid,
    task_id: Uuid,
) -> Result<TraceRerunClaim, sqlx::Error> {
    let row: Option<(
        String,
        Option<Uuid>,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
        String,
    )> = sqlx::query_as(
        r#"SELECT promotion.status,promotion.re_run_task_id,
                  promotion.re_run_outcome,promotion.re_run_claimed_at,trace.outcome
           FROM trace_skill_promotions promotion
           JOIN agent_run_traces trace
             ON trace.id=promotion.trace_id
            AND trace.company_id=promotion.company_id
           WHERE promotion.id=$1 AND promotion.company_id=$2
           FOR UPDATE OF promotion
           FOR SHARE OF trace"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, existing_task, existing_outcome, claimed_at, trace_outcome)) = row else {
        return Ok(TraceRerunClaim::NotProposed);
    };
    if status != "proposed" {
        return Ok(TraceRerunClaim::NotProposed);
    }
    if trace_outcome == "settlement_pending" {
        return Ok(TraceRerunClaim::SourceTracePending);
    }
    let fresh = claimed_at.is_some_and(|at| {
        at > chrono::Utc::now() - chrono::Duration::minutes(TRACE_RERUN_LAUNCH_LEASE_MINUTES)
    });
    let active_execution = if !fresh && existing_outcome.is_none() {
        match (existing_task, claimed_at) {
            (Some(existing_task), Some(claimed_at)) => {
                trace_rerun_task_is_active_tx(tx, company_id, existing_task, claimed_at).await?
            }
            _ => false,
        }
    } else {
        false
    };
    if existing_task == Some(task_id) && (existing_outcome.is_some() || fresh || active_execution) {
        return Ok(TraceRerunClaim::AlreadyClaimed);
    }
    if let Some(existing_task) = existing_task.filter(|_| existing_outcome.is_none()) {
        if fresh || active_execution {
            return Ok(TraceRerunClaim::InProgress(existing_task));
        }
    }
    sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET re_run_task_id=$3,re_run_trace_id=NULL,re_run_outcome=NULL,re_run_at=NULL,
               re_run_claimed_at=now(),re_run_expected_run_id=NULL,
               updated_at=now()
           WHERE id=$1 AND company_id=$2 AND status='proposed'"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .bind(task_id)
    .execute(&mut **tx)
    .await?;
    Ok(TraceRerunClaim::Claimed)
}

#[allow(clippy::too_many_arguments)]
async fn release_unbound_trace_rerun_claim_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    promotion_id: Uuid,
    task_id: Uuid,
    actor: &str,
    reason: &str,
    launch: Option<&Value>,
    governance: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    let released = sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET re_run_task_id=NULL,re_run_trace_id=NULL,re_run_outcome=NULL,
               re_run_at=NULL,re_run_claimed_at=NULL,re_run_expected_run_id=NULL,
               updated_at=now()
           WHERE id=$1 AND company_id=$2 AND re_run_task_id=$3
             AND status='proposed' AND re_run_outcome IS NULL
             AND re_run_expected_run_id IS NULL"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .bind(task_id)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?
    .rows_affected();
    if released != 1 {
        return Err(db_err(sqlx::Error::Protocol(
            "unbound trace rerun claim was not released exactly once".into(),
        )));
    }
    record_trace_promotion_event(
        tx,
        company_id,
        actor,
        promotion_id,
        "trace_skill_rerun_dispatch_rejected",
        json!({
            "task_id": task_id,
            "reason": reason,
            "dispatch_started": launch.and_then(|value| value.get("started")).and_then(Value::as_bool),
            "dispatch_reused": launch.and_then(|value| value.get("reused")).and_then(Value::as_bool),
            "dispatch_run_id": launch
                .and_then(|value| value.get("run_id"))
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok()),
        }),
        governance,
    )
    .await
}

async fn list_trace_skill_promotions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(promotion)::jsonb
           FROM trace_skill_promotions promotion
           JOIN agent_run_traces trace
             ON trace.id=promotion.trace_id
            AND trace.company_id=promotion.company_id
           WHERE promotion.company_id = $1
             AND trace.outcome <> 'settlement_pending'
           ORDER BY promotion.created_at DESC
           LIMIT 200"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|row| row.0)
    .collect::<Vec<_>>();

    Ok(Json(json!({ "trace_skill_promotions": rows })))
}

#[derive(Deserialize)]
struct ReflexQueueQuery {
    #[serde(default)]
    all: Option<String>,
}

async fn list_reflex_queue(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<ReflexQueueQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let include_all = q
        .all
        .as_deref()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let rows = if include_all {
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"SELECT (row_to_json(tsp)::jsonb || jsonb_build_object('trace_task_id', art.task_id))::jsonb
               FROM trace_skill_promotions tsp
               JOIN agent_run_traces art
                 ON art.id = tsp.trace_id
                AND art.company_id = tsp.company_id
               WHERE tsp.company_id = $1 AND tsp.status = 'proposed'
                 AND art.outcome <> 'settlement_pending'
               ORDER BY tsp.created_at DESC
               LIMIT 100"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"SELECT (row_to_json(tsp)::jsonb || jsonb_build_object('trace_task_id', art.task_id))::jsonb
               FROM trace_skill_promotions tsp
               JOIN agent_run_traces art
                 ON art.id = tsp.trace_id
                AND art.company_id = tsp.company_id
               WHERE tsp.company_id = $1
                 AND tsp.status = 'proposed'
                 AND art.outcome <> 'settlement_pending'
                 AND (
                   tsp.source_outcome != 'success'
                   OR tsp.proposed_by = 'trace2skill_reflex'
                   OR jsonb_array_length(COALESCE(tsp.error_taxonomy->'tool_failures', '[]'::jsonb)) > 0
                 )
               ORDER BY tsp.created_at DESC
               LIMIT 100"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
    }
    .map_err(db_err)?
    .into_iter()
    .map(|row| row.0)
    .collect::<Vec<_>>();

    Ok(Json(json!({ "reflex_queue": rows, "count": rows.len() })))
}

async fn re_run_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company_id, promotion_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ReRunTraceSkillPromotionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result = re_run_trace_skill_promotion_inner(
        st.clone(),
        company_id,
        promotion_id,
        headers,
        admission,
        &body,
    )
    .await;
    if let Err((status, Json(error))) = &result {
        if status.is_client_error() {
            super::http_worker::record_dispatch_refusal(
                &st,
                company_id,
                body.task_id,
                body.actor.clone(),
                hsm_agent_runtime::RuntimeSurface::Console,
                *status,
                error,
                None,
            )
            .await;
        }
    }
    result
}

async fn re_run_trace_skill_promotion_inner(
    st: ConsoleState,
    company_id: Uuid,
    promotion_id: Uuid,
    headers: HeaderMap,
    admission: super::http_api::VerifiedMutationAdmission,
    body: &ReRunTraceSkillPromotionBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    admission.require_company(company_id)?;
    let claimed = clean_actor(body.actor.as_deref(), "operator");
    let mut tx = pool.begin().await.map_err(db_err)?;
    let (actor, governance) =
        trace_rerun_admission_tx(&mut tx, company_id, &headers, &admission, &claimed).await?;
    let task_ok: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE id = $1 AND company_id = $2)")
            .bind(body.task_id)
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
    if !task_ok {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "task not found for company"})),
        ));
    }

    let candidate_row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT proposed_skill_slug, proposed_body, skill_content_digest
         FROM trace_skill_promotions WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(promotion_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some((slug, candidate_body, body_digest)) = candidate_row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"promotion not found"})),
        ));
    };
    if body
        .skill_slug
        .as_deref()
        .is_some_and(|requested| requested.trim() != slug)
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"re-run must use the stored candidate skill",
                "code":"trace_skill_candidate_override_refused",
            })),
        ));
    }
    let candidate = hsm_api_contract::TraceSkillCandidate {
        promotion_id,
        company_id,
        task_id: body.task_id,
        slug,
        body: candidate_body,
        body_digest,
    };
    candidate.validate().map_err(|message| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error":message, "code":"trace_skill_candidate_invalid",
            })),
        )
    })?;

    match claim_trace_rerun_tx(&mut tx, company_id, promotion_id, body.task_id)
        .await
        .map_err(db_err)?
    {
        TraceRerunClaim::Claimed => {}
        TraceRerunClaim::AlreadyClaimed => {
            tx.commit().await.map_err(db_err)?;
            return Ok(Json(json!({
                "trace_skill_promotion_id":promotion_id,
                "re_run_task_id":body.task_id,
                "started":false,
                "idempotent_replay":true,
                "message":"this task already owns the re-run claim"
            })));
        }
        TraceRerunClaim::InProgress(existing_task_id) => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"a trace promotion re-run is already in progress",
                    "re_run_task_id":existing_task_id
                })),
            ));
        }
        TraceRerunClaim::SourceTracePending => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"settlement-pending source traces cannot launch promotion re-runs",
                    "code":"trace_settlement_pending",
                })),
            ));
        }
        TraceRerunClaim::NotProposed => {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({"error":"promotion not found or not in proposed status"})),
            ));
        }
    }
    record_trace_promotion_event(
        &mut tx,
        company_id,
        &actor,
        promotion_id,
        "trace_skill_rerun_claimed",
        json!({"task_id":body.task_id,"skill_slug":candidate.slug,"skill_content_digest":candidate.body_digest}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

    let worker_body = super::ExecuteTaskWorkerBody {
        actor: Some(actor.clone()),
        prompt: None,
        prepared_knowledge: None,
        trace_skill_candidate: Some(candidate.clone()),
        skill_slug: Some(candidate.slug.clone()),
        ralph_iterations: Some(0),
        risk_level: None,
        backend: Some("coding_worker".into()),
        worker_lane: None,
        resume_if_stale: false,
        host_model_binding: None,
    };

    let launch = match super::http_worker::post_execute_task_worker_with_admission(
        &st,
        body.task_id,
        &headers,
        &admission,
        worker_body,
    )
    .await
    {
        Ok(Json(launch)) => launch,
        Err((code, response)) => {
            let mut failed_tx = pool.begin().await.map_err(db_err)?;
            release_unbound_trace_rerun_claim_tx(
                &mut failed_tx,
                company_id,
                promotion_id,
                body.task_id,
                &actor,
                "worker_dispatch_failed",
                None,
                &governance,
            )
            .await?;
            failed_tx.commit().await.map_err(db_err)?;
            return Err((code, response));
        }
    };
    let expected_run_id = match validate_trace_rerun_dispatch(&launch) {
        Ok(run_id) => run_id,
        Err(refusal) => {
            let mut rejected_tx = pool.begin().await.map_err(db_err)?;
            release_unbound_trace_rerun_claim_tx(
                &mut rejected_tx,
                company_id,
                promotion_id,
                body.task_id,
                &actor,
                refusal.code(),
                Some(&launch),
                &governance,
            )
            .await?;
            rejected_tx.commit().await.map_err(db_err)?;
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"trace promotion re-run requires a newly started, non-reused dispatch",
                    "code":refusal.code(),
                })),
            ));
        }
    };

    let mut started_tx = pool.begin().await.map_err(db_err)?;
    let bound = sqlx::query(
        r#"UPDATE trace_skill_promotions promotion
           SET re_run_expected_run_id=$4,updated_at=now()
           WHERE promotion.id=$1 AND promotion.company_id=$2
             AND promotion.re_run_task_id=$3
             AND promotion.re_run_outcome IS NULL
             AND promotion.re_run_expected_run_id IS NULL
             AND EXISTS (
                   SELECT 1 FROM agent_run_traces trace
                   WHERE trace.id=promotion.trace_id
                     AND trace.company_id=promotion.company_id
                     AND trace.outcome <> 'settlement_pending'
             )
             AND EXISTS (
                   SELECT 1 FROM agent_runs run
                   WHERE run.id=$4 AND run.company_id=promotion.company_id
                     AND run.task_id=promotion.re_run_task_id
             )"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .bind(body.task_id)
    .bind(expected_run_id)
    .execute(&mut *started_tx)
    .await
    .map_err(db_err)?
    .rows_affected();
    if bound != 1 {
        release_unbound_trace_rerun_claim_tx(
            &mut started_tx,
            company_id,
            promotion_id,
            body.task_id,
            &actor,
            "dispatch_binding_fence_refused",
            Some(&launch),
            &governance,
        )
        .await?;
        started_tx.commit().await.map_err(db_err)?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"new dispatch could not be bound to the same-company public source trace",
                "code":"dispatch_binding_fence_refused",
            })),
        ));
    }
    record_trace_promotion_event(
        &mut started_tx,
        company_id,
        &actor,
        promotion_id,
        "trace_skill_rerun_started",
        json!({"task_id":body.task_id,"run_id":expected_run_id,"skill_content_digest":candidate.body_digest}),
        &governance,
    )
    .await?;
    started_tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "trace_skill_promotion_id": promotion_id,
        "re_run_task_id": body.task_id,
        "re_run_expected_run_id": expected_run_id,
        "started": true,
        "message": "execute-worker started; re_run_outcome updates when the task trace flushes",
    })))
}

async fn create_trace_skill_proposal(
    State(st): State<ConsoleState>,
    Path((company_id, trace_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<CreateTraceSkillProposalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let trace_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_run_traces WHERE id = $1 AND company_id = $2 AND outcome <> 'settlement_pending')",
    )
    .bind(trace_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    if !trace_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "trace not found"})),
        ));
    }

    let skill_slug = redact_secret_text(&body.skill_slug);
    let skill_slug = clean_required("skill_slug", &skill_slug)?;
    // Compare identity in the clear; redaction is applied only when persisting
    // an unauthenticated claim (below). Redacting before the comparison would
    // turn a credential-shaped-but-legitimate principal name into "[redacted]",
    // which could never match its own authenticated principal.
    let claimed_actor = clean_actor(body.proposed_by.as_deref(), "trace2skill");
    let name = redact_secret_text(
        body.name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(skill_slug),
    );
    let description = redact_secret_text(clean_optional(body.description.as_deref()));
    let skill_body = redact_secret_text(clean_optional(body.body.as_deref()));
    let memory_title = redact_secret_text(
        body.memory_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(""),
    );
    let memory_body = redact_secret_text(
        body.memory_body
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(""),
    );
    let memory_tags = clean_tags(body.memory_tags)
        .into_iter()
        .map(|tag| redact_secret_text(&tag))
        .collect::<Vec<_>>();
    let skill_content_digest = skill_body_digest(&skill_body);

    let mut tx = pool.begin().await.map_err(db_err)?;
    // "trace2skill" is this endpoint's "unspecified proposer" sentinel — passed
    // to the shared guard so the impersonation rule matches the other lanes.
    let (proposed_by, auth, governance) =
        trace_mutation_guard_tx(&mut tx, company_id, &headers, &claimed_actor, "trace2skill")
            .await?;
    let promotion_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_skill_promotions
           (company_id, trace_id, proposed_skill_slug, proposed_name, proposed_description,
            proposed_body, proposed_memory_title, proposed_memory_body, proposed_memory_tags,
            proposed_by, skill_content_digest)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .bind(skill_slug)
    .bind(&name)
    .bind(&description)
    .bind(&skill_body)
    .bind((!memory_title.is_empty()).then_some(&memory_title))
    .bind((!memory_body.is_empty()).then_some(&memory_body))
    .bind(memory_tags)
    .bind(&proposed_by)
    .bind(&skill_content_digest)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, 'trace_skill_proposed', 'trace_skill_promotion', $3, $4, 'medium', $5)"#,
    )
    .bind(company_id)
    .bind(&proposed_by)
    .bind(promotion_id.to_string())
    .bind(SqlxJson(with_governance(
        redact_value(&json!({
            "trace_id": trace_id,
            "skill_slug": skill_slug,
            "skill_content_digest": skill_content_digest,
            "activation": "none"
        })),
        &governance,
    )))
    .bind(if auth.is_some() { "system" } else { "external" })
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "trace_skill_promotion_id": promotion_id,
        "status": "proposed",
        "activation": "none",
        "skill_content_digest": skill_content_digest,
        "governance": governance,
        "receipt": {
            "action": "trace_skill_proposed",
            "subject_type": "trace_skill_promotion",
            "subject_id": promotion_id,
        }
    })))
}

async fn activate_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company, id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<lifecycle::ActivateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result = verify_trace_skill_promotion_inner(
        st.clone(),
        company,
        id,
        headers,
        VerifyTraceSkillPromotionBody {
            decision: "approve".into(),
            verifier: None,
            notes: None,
            require_re_run_success: None,
            regression_eval_run_id: Some(body.regression_eval_run_id),
        },
        Some(body),
    )
    .await;
    lifecycle::refusal(&st, company, id, &result).await;
    result
}

async fn verify_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company_id, promotion_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<VerifyTraceSkillPromotionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    use crate::control_loop_metrics::{Phase, PhaseOutcome, PhaseTimer};
    let timer = PhaseTimer::start(Phase::Gate);
    let receipt_state = st.clone();
    let result =
        verify_trace_skill_promotion_inner(st, company_id, promotion_id, headers, body, None).await;
    if let Err((status, Json(error))) = &result {
        if status.is_client_error() {
            super::http_worker::record_governance_refusal(
                &receipt_state,
                company_id,
                "company-os-admission",
                "trace_skill_promotion_refused",
                "trace_skill_promotion",
                promotion_id.to_string(),
                *status,
                error,
            )
            .await;
        }
    }
    timer.finish(if result.is_ok() {
        PhaseOutcome::Ok
    } else {
        PhaseOutcome::Failed
    });
    result
}

async fn verify_trace_skill_promotion_inner(
    st: ConsoleState,
    company_id: Uuid,
    promotion_id: Uuid,
    headers: HeaderMap,
    body: VerifyTraceSkillPromotionBody,
    activation: Option<lifecycle::ActivateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let claimed_verifier = body.verifier.as_deref().unwrap_or("").trim().to_owned();
    let decision = body.decision.trim();
    if !matches!(decision, "approve" | "reject") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "decision must be approve or reject"})),
        ));
    }

    #[derive(sqlx::FromRow)]
    struct PromotionRow {
        trace_id: Uuid,
        proposed_skill_slug: String,
        proposed_name: String,
        proposed_description: String,
        proposed_body: String,
        skill_content_digest: String,
        proposed_memory_title: Option<String>,
        proposed_memory_body: Option<String>,
        proposed_memory_tags: Vec<String>,
        proposed_by: String,
        status: String,
        re_run_task_id: Option<Uuid>,
        re_run_expected_run_id: Option<Uuid>,
        re_run_trace_id: Option<Uuid>,
        re_run_outcome: Option<String>,
        source_outcome: String,
        trace_outcome: String,
        self_improvement_proposal_id: Option<Uuid>,
        verifier_identity_id: Option<Uuid>,
        reviewer_identity_id: Option<Uuid>,
        activation_generation: i64,
        regression_eval_run_id: Option<Uuid>,
        evidence_trace_ids: Vec<Uuid>,
        evidence_task_ids: Vec<Uuid>,
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    let (verifier, auth, governance) =
        trace_human_approval_guard_tx(&mut tx, company_id, &headers, &claimed_verifier).await?;
    if auth.is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"error":"authenticated principal token required to verify a trace promotion"}),
            ),
        ));
    }
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &verifier,
        auth.as_ref().expect("authenticated token was required"),
    )
    .await
    .map_err(db_err)?
    else {
        return Err(super::tool_call_approvals::human_membership_required());
    };
    let delegated_approval = governance
        .get("delegation")
        .and_then(|value| value.get("mode"))
        .and_then(Value::as_str)
        == Some("delegated");
    let administrative_verifier = matches!(human_authority.role.as_str(), "owner" | "admin");
    if !(administrative_verifier || delegated_approval) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"trace promotion approval requires an owner/admin or an explicit delegated approval scope"}),
            ),
        ));
    }
    let row = sqlx::query_as::<_, PromotionRow>(
        r#"SELECT promotion.trace_id, promotion.proposed_skill_slug,
                  promotion.proposed_name, promotion.proposed_description,
                  promotion.proposed_body, promotion.skill_content_digest,
                  promotion.proposed_memory_title,
                  promotion.proposed_memory_body, promotion.proposed_memory_tags,
                  promotion.proposed_by, promotion.status, promotion.re_run_task_id,
                  promotion.re_run_expected_run_id, promotion.re_run_trace_id,
                  promotion.re_run_outcome, promotion.source_outcome,
                  trace.outcome AS trace_outcome,
                  promotion.self_improvement_proposal_id, promotion.verifier_identity_id,
                  promotion.reviewer_identity_id, promotion.activation_generation, promotion.regression_eval_run_id,
                  promotion.evidence_trace_ids, promotion.evidence_task_ids
           FROM trace_skill_promotions promotion
           JOIN agent_run_traces trace
             ON trace.id=promotion.trace_id
            AND trace.company_id=promotion.company_id
           WHERE promotion.id = $1 AND promotion.company_id = $2
           FOR UPDATE OF promotion
           FOR SHARE OF trace"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;

    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "trace skill promotion not found"})),
        ));
    };
    if row.trace_outcome == "settlement_pending" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"settlement-pending source traces cannot be verified or promoted",
                "code":"trace_settlement_pending",
            })),
        ));
    }
    if row.status
        != if activation.is_some() {
            "verified"
        } else {
            "proposed"
        }
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": format!("cannot verify from status: {}", row.status)})),
        ));
    }

    if decision == "reject" {
        sqlx::query(
            r#"UPDATE trace_skill_promotions
               SET status = 'rejected', verifier = $1, verifier_notes = $2,
                   verified_at = now(), updated_at = now()
               WHERE id = $3 AND company_id = $4"#,
        )
        .bind(&verifier)
        .bind(body.notes.as_deref().map(redact_secret_text))
        .bind(promotion_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        record_trace_promotion_event(
            &mut tx,
            company_id,
            &verifier,
            promotion_id,
            "trace_skill_rejected",
            json!({
                "trace_id": row.trace_id,
                "human_authority": {
                    "principal_token_id":human_authority.token_id,
                    "membership_id":human_authority.membership_id,
                    "human_identity_id":human_authority.human_identity_id,
                    "role":human_authority.role,
                },
            }),
            &governance,
        )
        .await?;
        tx.commit().await.map_err(db_err)?;
        return Ok(Json(
            json!({ "trace_skill_promotion_id": promotion_id, "status": "rejected" }),
        ));
    }

    let verifier_token_id = auth
        .as_ref()
        .and_then(|value| value.get("principal_token_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error":"trace promotion verifier receipt lacks an immutable principal token id",
                    "code":"trace_skill_verifier_principal_id_required",
                })),
            )
    })?;
    let principal_ids = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"SELECT COALESCE(proposer_membership.human_identity_id,proposer_token.principal_id),
                  verifier_membership.human_identity_id
             FROM governance_events proposal_receipt
             JOIN company_principal_tokens proposer_token
               ON proposer_token.company_id=proposal_receipt.company_id
              AND proposer_token.id=(proposal_receipt.payload #>> '{governance,principal_token_id}')::uuid
             JOIN company_principal_tokens verifier_token
               ON verifier_token.company_id=proposal_receipt.company_id
              AND verifier_token.id=$4
             LEFT JOIN company_human_memberships proposer_membership
               ON proposer_token.principal_kind='human_membership'
              AND proposer_membership.company_id=proposer_token.company_id
              AND proposer_membership.id=proposer_token.principal_id
             JOIN company_human_memberships verifier_membership
               ON verifier_token.principal_kind='human_membership'
              AND verifier_membership.company_id=verifier_token.company_id
              AND verifier_membership.id=verifier_token.principal_id
            WHERE proposal_receipt.company_id=$1
              AND proposal_receipt.action='trace_skill_proposed'
              AND proposal_receipt.subject_type='trace_skill_promotion'
              AND proposal_receipt.subject_id=$2
              AND proposal_receipt.actor=$3
              AND proposal_receipt.origin='system'
            ORDER BY proposal_receipt.created_at ASC
            LIMIT 1
            FOR SHARE OF proposer_token,verifier_token"#,
    )
    .bind(company_id)
    .bind(promotion_id.to_string())
    .bind(&row.proposed_by)
    .bind(verifier_token_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error":"skill activation requires an immutable authenticated proposer receipt",
                "code":"trace_skill_proposer_principal_id_required",
            })),
        )
    })?;
    let (proposer_principal_id, verifier_principal_id) = principal_ids;
    if proposer_principal_id == verifier_principal_id
        || verifier_principal_id != human_authority.human_identity_id
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"skill activation requires a verifier principal distinct from the proposer",
                "code":"trace_skill_separate_verifier_required",
                "proposer_principal_id":proposer_principal_id,
                "verifier_principal_id":verifier_principal_id,
            })),
        ));
    }

    let recomputed_digest = skill_body_digest(&row.proposed_body);
    if recomputed_digest != row.skill_content_digest {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"proposed skill body no longer matches its immutable evidence digest",
                "code":"trace_skill_digest_mismatch",
            })),
        ));
    }

    // Exact rerun evidence is mandatory. The legacy request flag remains
    // accepted for wire compatibility but can no longer weaken this gate.
    let _legacy_require_re_run_success = body.require_re_run_success;
    {
        if row.re_run_task_id.is_none() {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "re-run required before approve",
                    "hint": "POST .../trace-skill-promotions/{id}/re-run with task_id, wait for success, then approve",
                    "source_outcome": row.source_outcome,
                })),
            ));
        }
        if row.re_run_outcome.as_deref() != Some("success") {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "re-run has not succeeded yet",
                    "re_run_task_id": row.re_run_task_id,
                    "re_run_outcome": row.re_run_outcome,
                })),
            ));
        }
        let exact_rerun = match (
            row.re_run_task_id,
            row.re_run_expected_run_id,
            row.re_run_trace_id,
        ) {
            (Some(task_id), Some(run_id), Some(trace_id)) => sqlx::query_scalar::<_, i32>(
                r#"SELECT 1
                       FROM agent_run_traces trace
                       JOIN agent_runs run
                         ON run.id=trace.run_id
                        AND run.company_id=trace.company_id
                        AND run.task_id=trace.task_id
                       WHERE trace.id=$1 AND trace.company_id=$2
                         AND trace.task_id=$3 AND trace.run_id=$4
                         AND trace.outcome='success'
                         AND trace.skill_snapshot_slug=$5
                         AND trace.skill_snapshot_body_hash=$6
                         AND run.status='success' AND run.finished_at IS NOT NULL
                       FOR SHARE OF trace,run"#,
            )
            .bind(trace_id)
            .bind(company_id)
            .bind(task_id)
            .bind(run_id)
            .bind(&row.proposed_skill_slug)
            .bind(&row.skill_content_digest)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
            .is_some(),
            _ => false,
        };
        if !exact_rerun {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"re-run success is not bound to the exact task, run, and candidate skill snapshot",
                    "code":"trace_rerun_exact_binding_required",
                    "re_run_task_id":row.re_run_task_id,
                    "re_run_expected_run_id":row.re_run_expected_run_id,
                    "re_run_trace_id":row.re_run_trace_id,
                })),
            ));
        }
    }

    #[derive(sqlx::FromRow)]
    struct RepeatedTraceEvidence {
        trace_id: Uuid,
        task_id: Uuid,
    }
    let repeated = sqlx::query_as::<_, RepeatedTraceEvidence>(
        r#"SELECT trace.id AS trace_id, trace.task_id
             FROM trace_skill_promotions evidence
             JOIN agent_run_traces trace
               ON trace.id=evidence.trace_id
              AND trace.company_id=evidence.company_id
            WHERE evidence.company_id=$1
              AND evidence.proposed_skill_slug=$2
              AND evidence.skill_content_digest=$3
              AND evidence.status IN ('proposed','verified','promoted')
              AND trace.outcome='success'
              AND trace.skill_snapshot_slug=$2
              AND trace.skill_snapshot_body_hash=$3
              AND trace.task_id IS NOT NULL
            ORDER BY trace.task_id, trace.id"#,
    )
    .bind(company_id)
    .bind(&row.proposed_skill_slug)
    .bind(&row.skill_content_digest)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    let mut evidence_task_ids = repeated
        .iter()
        .map(|evidence| evidence.task_id)
        .collect::<Vec<_>>();
    evidence_task_ids.sort_unstable();
    evidence_task_ids.dedup();
    if evidence_task_ids.len() < 3 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"skill promotion requires successful matching traces from at least three distinct tasks",
                "code":"trace_skill_distinct_task_evidence_required",
                "required_task_count":3,
                "observed_task_count":evidence_task_ids.len(),
                "skill_slug":row.proposed_skill_slug,
                "skill_content_digest":row.skill_content_digest,
            })),
        ));
    }
    let mut evidence_trace_ids = repeated
        .iter()
        .map(|evidence| evidence.trace_id)
        .collect::<Vec<_>>();
    evidence_trace_ids.sort_unstable();
    evidence_trace_ids.dedup();

    #[derive(sqlx::FromRow)]
    struct RegressionEvalEvidence {
        passed: bool,
        n_tasks: i32,
        skill_slug: Option<String>,
        skill_version: Option<String>,
        scorer_version: Option<String>,
        dataset_content_hash: Option<String>,
        model_id: Option<String>,
        model_source: Option<String>,
    }
    let regression_eval_run_id = body.regression_eval_run_id.ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error":"a passed attributable regression eval is required before skill promotion",
                "code":"trace_skill_regression_eval_required",
            })),
        )
    })?;
    let eval = sqlx::query_as::<_, RegressionEvalEvidence>(
        r#"SELECT passed,n_tasks,skill_slug,skill_version,scorer_version,dataset_content_hash,
                  model_id,model_source
             FROM company_eval_runs
            WHERE id=$1 AND company_id=$2
            FOR SHARE"#,
    )
    .bind(regression_eval_run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error":"regression eval run is not attributable to this company",
                "code":"trace_skill_regression_eval_not_found",
            })),
        )
    })?;
    let scorer_attributed = eval
        .scorer_version
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let dataset_attributed = eval
        .dataset_content_hash
        .as_deref()
        .is_some_and(|value| value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit()));
    if !eval.passed
        || eval.n_tasks < 1
        || eval.skill_slug.as_deref() != Some(row.proposed_skill_slug.as_str())
        || eval.skill_version.as_deref() != Some(row.skill_content_digest.as_str())
        || !scorer_attributed
        || !dataset_attributed
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"regression eval is not a passed, attributable result for the exact proposed skill revision",
                "code":"trace_skill_regression_eval_not_attributable",
                "expected_skill_slug":row.proposed_skill_slug,
                "expected_skill_version":row.skill_content_digest,
                "passed":eval.passed,
                "n_tasks":eval.n_tasks,
                "skill_slug":eval.skill_slug,
                "skill_version":eval.skill_version,
                "scorer_version_present":scorer_attributed,
                "dataset_content_hash_present":dataset_attributed,
            })),
        ));
    }

    // Record the model the regression eval ran on only when a governed
    // authority named it (`model_source`); a bare caller-labelled `model_id`
    // is unattributed and stays out of the promotion evidence.
    let validated_on_model = match (eval.model_id.as_deref(), eval.model_source.as_deref()) {
        (Some(model), Some(source)) if !model.trim().is_empty() && !source.trim().is_empty() => {
            Some(model.trim().to_string())
        }
        _ => None,
    };

    if let Some(ref activation) = activation {
        if row.evidence_trace_ids != evidence_trace_ids
            || row.evidence_task_ids != evidence_task_ids
        {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"code":"trace_skill_verified_evidence_changed","error":"activation must retain the exact verified trace and task evidence"}),
                ),
            ));
        }
        if row.regression_eval_run_id != Some(activation.regression_eval_run_id) {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"code":"trace_skill_verified_eval_changed","error":"activation must retain the exact verified regression evaluation"}),
                ),
            ));
        }
        lifecycle::activation_gate_tx(
            &mut tx,
            company_id,
            &row.proposed_skill_slug,
            &row.skill_content_digest,
            row.verifier_identity_id,
            row.reviewer_identity_id,
            row.activation_generation,
            human_authority.human_identity_id,
            proposer_principal_id,
            activation,
        )
        .await?;
    } else {
        sqlx::query("UPDATE trace_skill_promotions SET status='verified',verifier=$3,verifier_notes=$4,verified_at=now(),verifier_identity_id=$5,evidence_trace_ids=$6,evidence_task_ids=$7,evidence_task_count=$8,regression_eval_run_id=$9,updated_at=now() WHERE company_id=$1 AND id=$2")
            .bind(company_id).bind(promotion_id).bind(&verifier)
            .bind(body.notes.as_deref().map(redact_secret_text))
            .bind(human_authority.human_identity_id).bind(&evidence_trace_ids)
            .bind(&evidence_task_ids).bind(evidence_task_ids.len() as i32)
            .bind(regression_eval_run_id).execute(&mut *tx).await.map_err(db_err)?;
        record_trace_promotion_event(&mut tx, company_id, &verifier, promotion_id,
            "trace_skill_verified", json!({"skill_content_digest":row.skill_content_digest,
                "regression_eval_run_id":regression_eval_run_id,"proposer_principal_id":proposer_principal_id,
                "verifier_principal_id":human_authority.human_identity_id}), &governance).await?;
        tx.commit().await.map_err(db_err)?;
        return Ok(Json(
            json!({"trace_skill_promotion_id":promotion_id,"status":"verified",
            "skill_content_digest":row.skill_content_digest,"evidence_task_count":evidence_task_ids.len(),
            "regression_eval_run_id":regression_eval_run_id,"runtime_changed":false}),
        ));
    }

    let compound_timer = crate::control_loop_metrics::PhaseTimer::start(
        crate::control_loop_metrics::Phase::Compound,
    );
    let compound_result = async {
        let skill_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_skills WHERE company_id=$1 AND slug=$2)",
    )
    .bind(company_id)
    .bind(&row.proposed_skill_slug)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;
    if skill_exists {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"skill slug already exists; trace promotion cannot overwrite an existing skill"}),
            ),
        ));
    }
    let version = format!("1.0.0-trace.{}", &promotion_id.simple().to_string()[..12]);
    let contract = super::company_skills::CompanySkillContract {
        slug: row.proposed_skill_slug.clone(),
        name: row.proposed_name.clone(),
        description: row.proposed_description.clone(),
        version: version.clone(),
        owner: verifier.clone(),
        body: row.proposed_body.clone(),
        source: "trace2skill".into(),
        provenance: json!({
            "trace_id": row.trace_id,
            "trace_skill_promotion_id": promotion_id,
            "activation_generation": row.activation_generation + 1,
            "self_improvement_proposal_id": row.self_improvement_proposal_id,
            "skill_content_digest": row.skill_content_digest,
            "evidence_trace_ids": evidence_trace_ids,
            "evidence_task_ids": evidence_task_ids,
            "regression_eval_run_id": regression_eval_run_id,
            "proposer_principal_id": proposer_principal_id,
            "verifier_principal_id": row.verifier_identity_id,
            "reviewer_principal_id": row.reviewer_identity_id,
            "activator_principal_id": human_authority.human_identity_id,
        }),
        permissions: vec![super::company_skills::SkillPermission {
            permission: "company_context.read".into(),
            required: true,
        }],
        required_tools: vec!["company_operating_context".into()],
        expected_artifacts: vec![super::company_skills::ExpectedSkillArtifact {
            kind: "worker_trace".into(),
            required: true,
        }],
        eval_fixtures: vec![super::company_skills::SkillEvalFixture {
            fixture_id: format!("trace-replay-{}", &row.trace_id.simple().to_string()[..12]),
            prompt: format!("Replay the verified behavior derived from trace {}", row.trace_id),
            acceptance: json!({
                "source_trace_id": row.trace_id,
                "re_run_trace_id": row.re_run_trace_id,
                "required_outcome": "success",
            }),
        }],
        governance_class: super::company_skills::SkillGovernanceClass::ReadOnly,
        lifecycle: super::company_skills::SkillLifecycle::Promoted,
        promotion_evidence: Some(super::company_skills::SkillPromotionEvidence {
            reviewer: row.reviewer_identity_id.map(|id|id.to_string()).unwrap_or_default(),
            trace_ids: evidence_trace_ids
                .iter()
                .copied()
                .chain(row.re_run_trace_id)
                .map(|trace_id| trace_id.to_string())
                .collect(),
            gate_verdicts: vec![
                "three_distinct_tasks:passed".into(),
                "trace_replay:passed".into(),
                "regression_eval:passed".into(),
                "separate_verifier:passed".into(),
            ],
            regression_command: format!(
                "trace-skill-promotion verify {} with exact successful rerun",
                promotion_id
            ),
            validated_on_model,
        }),
        import_format: "company_skill".into(),
        skill_path: format!("trace2skill://{}", row.trace_id),
        dependencies: Vec::new(),
        signature: None,
        enabled: true,
        trust_state: super::company_skills::SkillTrustState::Reviewed,
        reload_generation: row.activation_generation + 1,
    };
    contract.validate().map_err(|error| (
        StatusCode::CONFLICT,
        Json(json!({"error":"promoted trace skill failed canonical contract validation","detail":error})),
    ))?;
    let content_sha256 = contract.content_sha256().map_err(|error| (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":error.to_string()})),
    ))?;
    let metadata = json!({
        "contract_version": super::company_skills::COMPANY_SKILL_CONTRACT_VERSION,
        "version": contract.version,
        "owner": contract.owner,
        "source": contract.source,
        "provenance": contract.provenance,
        "lifecycle": contract.lifecycle,
        "dependencies": contract.dependencies,
        "signature": contract.signature,
        "enabled": contract.enabled,
        "trust_state": contract.trust_state,
        "reload_generation": contract.reload_generation,
    });
    let promotion_evidence = serde_json::to_value(&contract.promotion_evidence).map_err(|error| (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":error.to_string()})),
    ))?;
    let skill_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_skills
           (company_id,slug,name,description,body,skill_path,source,
            contract_version,version,owner_ref,metadata,permissions,required_tools,
            expected_artifacts,eval_fixtures,governance_class,lifecycle,
            promotion_evidence,import_format,content_sha256)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&row.proposed_skill_slug)
    .bind(&row.proposed_name)
    .bind(&row.proposed_description)
    .bind(&row.proposed_body)
    .bind(&contract.skill_path)
    .bind(&contract.source)
    .bind(super::company_skills::COMPANY_SKILL_CONTRACT_VERSION)
    .bind(&contract.version)
    .bind(&contract.owner)
    .bind(SqlxJson(metadata))
    .bind(SqlxJson(json!(contract.permissions)))
    .bind(&contract.required_tools)
    .bind(SqlxJson(json!(contract.expected_artifacts)))
    .bind(SqlxJson(json!(contract.eval_fixtures)))
    .bind(contract.governance_class.as_str())
    .bind(contract.lifecycle.as_str())
    .bind(SqlxJson(promotion_evidence))
    .bind(&contract.import_format)
    .bind(&content_sha256)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    let memory_embed = if let (Some(title), Some(body)) = (
        row.proposed_memory_title.as_deref(),
        row.proposed_memory_body.as_deref(),
    ) {
        let mut mem_req = super::memory_arbitrator::MemoryWriteRequest::trace2skill_promotion(
            company_id,
            &row.proposed_skill_slug,
            title.to_string(),
            body.to_string(),
            row.proposed_memory_tags.clone(),
            &verifier,
        );
        mem_req.source_uri = Some(format!("trace-skill-promotion://{promotion_id}"));
        let id = match super::memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
            .await
            .map_err(db_err)?
        {
            super::memory_arbitrator::MemoryWriteTxOutcome::Stored { memory_id, inserted: true } => memory_id,
            super::memory_arbitrator::MemoryWriteTxOutcome::Stored { inserted: false, .. } => {
                return Err((StatusCode::CONFLICT, Json(json!({"code":"trace_skill_memory_shared","error":"promotion memory must be a newly owned row; shared merges cannot be rolled back safely"}))));
            }
            super::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
                let denial_error = denial.error();
                super::memory_arbitrator::rollback_and_persist_memory_denial(pool, tx, denial)
                    .await
                    .map_err(db_err)?;
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "code": "memory_admission_denied",
                        "error": denial_error.to_string(),
                    })),
                ));
            }
        };
        Some((id, mem_req.title, mem_req.body))
    } else {
        None
    };
    let memory_id = memory_embed.as_ref().map(|(id, _, _)| *id);

    sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET status = 'promoted', activated_by = $1, activation_notes = $2,
               promoted_skill_id = $3, promoted_memory_id = $4,
               evidence_trace_ids=$5,evidence_task_ids=$6,evidence_task_count=$7,
               regression_eval_run_id=$8,activation_generation=activation_generation+1,
               activator_identity_id=$11,activation_evidence=$12,activated_skill_content_sha256=$13,activated_at=now(),updated_at = now()
           WHERE id = $9 AND company_id = $10"#,
    )
    .bind(&verifier)
    .bind(body.notes.as_deref().map(redact_secret_text))
    .bind(skill_id)
    .bind(memory_id)
    .bind(&evidence_trace_ids)
    .bind(&evidence_task_ids)
    .bind(evidence_task_ids.len() as i32)
    .bind(regression_eval_run_id)
    .bind(promotion_id)
    .bind(company_id)
    .bind(human_authority.human_identity_id)
    .bind(SqlxJson(json!({"held_out_eval_run_id":activation.as_ref().map(|a|a.held_out_eval_run_id),
        "canary_eval_run_id":activation.as_ref().map(|a|a.canary_eval_run_id),
        "baseline_digest":"absent","candidate_digest":row.skill_content_digest,
        "rollback_plan":activation.as_ref().map(|a|redact_secret_text(&a.rollback_reason))})))
    .bind(&content_sha256)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    record_trace_promotion_event(
        &mut tx,
        company_id,
        &verifier,
        promotion_id,
        "trace_skill_promoted",
        json!({
            "trace_id": row.trace_id,
            "human_authority": {
                "principal_token_id":human_authority.token_id,
                "membership_id":human_authority.membership_id,
                "human_identity_id":human_authority.human_identity_id,
                "role":human_authority.role,
            },
            "self_improvement_proposal_id": row.self_improvement_proposal_id,
            "trace_skill_promotion_id": promotion_id,
            "skill_id": skill_id,
            "memory_id": memory_id,
            "skill_slug": row.proposed_skill_slug,
            "version": version,
            "content_sha256": content_sha256,
            "skill_content_digest": row.skill_content_digest,
            "evidence_trace_ids": evidence_trace_ids,
            "evidence_task_ids": evidence_task_ids,
            "regression_eval_run_id": regression_eval_run_id,
            "proposer_principal_id": proposer_principal_id,
            "verifier_principal_id": row.verifier_identity_id,
            "reviewer_principal_id": row.reviewer_identity_id,
            "activator_principal_id": human_authority.human_identity_id,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

        if let Some((id, title, body)) = memory_embed {
            super::memory_arbitrator::spawn_memory_embed(pool, id, title, body);
        }

        Ok(Json(json!({
            "trace_skill_promotion_id": promotion_id,
            "status": "promoted",
            "skill_id": skill_id,
            "memory_id": memory_id,
            "skill_content_digest": row.skill_content_digest,
            "evidence_task_count": evidence_task_ids.len(),
            "regression_eval_run_id": regression_eval_run_id,
            "activation_generation": row.activation_generation + 1
        })))
    }
    .await;
    compound_timer.finish(crate::control_loop_metrics::PhaseOutcome::from_result(
        &compound_result,
    ));
    compound_result
}

async fn record_trace_promotion_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    promotion_id: Uuid,
    action: &str,
    payload: Value,
    governance: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, 'trace_skill_promotion', $4, $5, 'high', 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(promotion_id.to_string())
    .bind(SqlxJson(with_governance(
        redact_value(&payload),
        governance,
    )))
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;
    Ok(())
}

fn clean_required<'a>(
    field: &'static str,
    raw: &'a str,
) -> Result<&'a str, (StatusCode, Json<Value>)> {
    let value = raw.trim();
    if value.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("{field} is required")})),
        ));
    }
    Ok(value)
}

fn clean_optional(raw: Option<&str>) -> &str {
    raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("")
}

fn clean_actor(raw: Option<&str>, fallback: &str) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn clean_tags(tags: Vec<String>) -> Vec<String> {
    tags.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(16)
        .collect()
}

fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.trace_skill_promotion", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}

#[cfg(test)]
mod dispatch_fence_tests;

#[cfg(test)]
mod deletion_regression_tests;

#[cfg(test)]
mod rerun_execution_lease_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_launch_claim_does_not_supersede_a_long_running_agent_run(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('trace-long-run','Trace long run') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces (company_id,actor,prompt_hash,outcome) VALUES ($1,'worker','long-run-trace','error') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let promotion_id: Uuid = sqlx::query_scalar(
            "INSERT INTO trace_skill_promotions (company_id,trace_id,proposed_skill_slug,source_outcome) VALUES ($1,$2,'long-run-skill','error') RETURNING id",
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_a: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id,title,state,priority,display_number) VALUES ($1,'Long rerun','open',0,1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_b: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id,title,state,priority,display_number) VALUES ($1,'Competing rerun','open',0,2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::query(
            "UPDATE trace_skill_promotions SET re_run_task_id=$2,re_run_claimed_at=now()-interval '11 minutes' WHERE id=$1",
        )
        .bind(promotion_id)
        .bind(task_a)
        .execute(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs (company_id,task_id,external_system,status,started_at) VALUES ($1,$2,'hsm','running',now()-interval '12 minutes') RETURNING id",
        )
        .bind(company_id)
        .bind(task_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut unrelated_tx = pool.begin().await.unwrap();
        let unrelated = claim_trace_rerun_tx(&mut unrelated_tx, company_id, promotion_id, task_b)
            .await
            .unwrap();
        assert_eq!(
            unrelated,
            TraceRerunClaim::Claimed,
            "a run that predates the rerun claim cannot extend its execution lease"
        );
        unrelated_tx.rollback().await.unwrap();
        sqlx::query("UPDATE agent_runs SET started_at=now()-interval '10 minutes' WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();

        let mut live_tx = pool.begin().await.unwrap();
        let live = claim_trace_rerun_tx(&mut live_tx, company_id, promotion_id, task_b)
            .await
            .unwrap();
        assert_eq!(live, TraceRerunClaim::InProgress(task_a));
        live_tx.rollback().await.unwrap();

        sqlx::query("UPDATE agent_runs SET status='error',finished_at=now() WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let mut recovered_tx = pool.begin().await.unwrap();
        let recovered = claim_trace_rerun_tx(&mut recovered_tx, company_id, promotion_id, task_b)
            .await
            .unwrap();
        assert_eq!(recovered, TraceRerunClaim::Claimed);
        recovered_tx.rollback().await.unwrap();
    }
}

#[cfg(test)]
mod governance_adoption_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rerun_admission_revalidates_token_scope_and_actor_claim(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('trace-rerun-admission','Trace rerun admission') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'trace-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'trace-operator','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = format!("hsmp_trace_rerun_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'trace-operator',$2,'trace-root','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'trace-root','trace-operator',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(SCOPE_TRACE_PROMOTION)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "trace-operator".to_string(),
            platform_authority: false,
        };

        let mut admitted_tx = pool.begin().await.unwrap();
        let (actor, governance) = trace_rerun_admission_tx(
            &mut admitted_tx,
            company_id,
            &headers,
            &admission,
            "operator",
        )
        .await
        .expect("verified trace operator admitted");
        assert_eq!(actor, "trace-operator");
        assert_eq!(governance["scope"], SCOPE_TRACE_PROMOTION);
        admitted_tx.commit().await.unwrap();

        let mut forged_claim_tx = pool.begin().await.unwrap();
        let forged_claim = trace_rerun_admission_tx(
            &mut forged_claim_tx,
            company_id,
            &headers,
            &admission,
            "another-operator",
        )
        .await
        .expect_err("body actor cannot impersonate the token principal");
        assert_eq!(forged_claim.0, StatusCode::FORBIDDEN);
        forged_claim_tx.rollback().await.unwrap();

        let mut forged_admission_tx = pool.begin().await.unwrap();
        let forged_admission = trace_rerun_admission_tx(
            &mut forged_admission_tx,
            company_id,
            &headers,
            &super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "forged-admission".to_string(),
                platform_authority: false,
            },
            "operator",
        )
        .await
        .expect_err("admitted identity must still match the live token");
        assert_eq!(forged_admission.0, StatusCode::UNAUTHORIZED);
        forged_admission_tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rerun_claim_is_idempotent_and_rejects_a_concurrent_different_task(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('trace-rerun-claim','Trace rerun claim') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces (company_id,actor,prompt_hash,outcome) VALUES ($1,'worker','claim-trace','error') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let promotion_id: Uuid = sqlx::query_scalar(
            "INSERT INTO trace_skill_promotions (company_id,trace_id,proposed_skill_slug,source_outcome) VALUES ($1,$2,'claim-skill','error') RETURNING id",
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_a: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id,title,state,priority,display_number) VALUES ($1,'Rerun A','open',0,1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_b: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id,title,state,priority,display_number) VALUES ($1,'Rerun B','open',0,2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let mut first_tx = pool.begin().await.unwrap();
        let first = claim_trace_rerun_tx(&mut first_tx, company_id, promotion_id, task_a)
            .await
            .unwrap();
        assert_eq!(first, TraceRerunClaim::Claimed);
        first_tx.commit().await.unwrap();

        let mut replay_tx = pool.begin().await.unwrap();
        let replay = claim_trace_rerun_tx(&mut replay_tx, company_id, promotion_id, task_a)
            .await
            .unwrap();
        assert_eq!(replay, TraceRerunClaim::AlreadyClaimed);
        replay_tx.rollback().await.unwrap();

        let mut competing_tx = pool.begin().await.unwrap();
        let competing = claim_trace_rerun_tx(&mut competing_tx, company_id, promotion_id, task_b)
            .await
            .unwrap();
        assert_eq!(competing, TraceRerunClaim::InProgress(task_a));
        competing_tx.rollback().await.unwrap();

        sqlx::query(
            "UPDATE trace_skill_promotions SET re_run_claimed_at=now()-interval '11 minutes' WHERE id=$1",
        )
        .bind(promotion_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut same_task_recovery_tx = pool.begin().await.unwrap();
        let same_task_recovered =
            claim_trace_rerun_tx(&mut same_task_recovery_tx, company_id, promotion_id, task_a)
                .await
                .unwrap();
        assert_eq!(
            same_task_recovered,
            TraceRerunClaim::Claimed,
            "an idempotent replay is only valid while the launch claim lease is fresh"
        );
        same_task_recovery_tx.rollback().await.unwrap();

        sqlx::query(
            "UPDATE trace_skill_promotions SET re_run_claimed_at=now()-interval '11 minutes' WHERE id=$1",
        )
        .bind(promotion_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut recovery_tx = pool.begin().await.unwrap();
        let recovered = claim_trace_rerun_tx(&mut recovery_tx, company_id, promotion_id, task_b)
            .await
            .unwrap();
        assert_eq!(
            recovered,
            TraceRerunClaim::Claimed,
            "stale launch claims need lease recovery"
        );
        recovery_tx.rollback().await.unwrap();

        let completed_run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,'error',now()) RETURNING id",
        )
        .bind(company_id)
        .bind(task_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"UPDATE trace_skill_promotions
               SET re_run_task_id=$2,re_run_trace_id=$3,re_run_outcome='error',
                   re_run_at=now(),re_run_claimed_at=now()-interval '11 minutes',
                   re_run_expected_run_id=$4
               WHERE id=$1"#,
        )
        .bind(promotion_id)
        .bind(task_a)
        .bind(trace_id)
        .bind(completed_run_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut completed_reclaim_tx = pool.begin().await.unwrap();
        let completed_reclaim =
            claim_trace_rerun_tx(&mut completed_reclaim_tx, company_id, promotion_id, task_b)
                .await
                .unwrap();
        assert_eq!(completed_reclaim, TraceRerunClaim::Claimed);
        let reset: (Uuid, Option<Uuid>, Option<Uuid>, Option<String>) = sqlx::query_as(
            r#"SELECT re_run_task_id,re_run_expected_run_id,re_run_trace_id,re_run_outcome
               FROM trace_skill_promotions WHERE id=$1"#,
        )
        .bind(promotion_id)
        .fetch_one(&mut *completed_reclaim_tx)
        .await
        .unwrap();
        assert_eq!(reset, (task_b, None, None, None));
        completed_reclaim_tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn clean_install_validates_tenant_constraints_and_exposes_violation_audit(
        pool: sqlx::PgPool,
    ) {
        let constraints: Vec<(String, bool, bool)> = sqlx::query_as(
            r#"WITH expected(constraint_name,child_column) AS (
                   VALUES ('task_dependencies_task_tenant_fk'::TEXT,'task_id'::TEXT),
                          ('task_dependencies_depends_tenant_fk'::TEXT,'depends_on_task_id'::TEXT)
               )
               SELECT expected.constraint_name,
                      constraint_definition.convalidated,
                      constraint_definition.contype='f'
                      AND constraint_definition.confrelid='tasks'::regclass
                      AND constraint_definition.conkey=ARRAY[
                          (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname='company_id' AND NOT attisdropped),
                          (SELECT attnum FROM pg_attribute WHERE attrelid='task_dependencies'::regclass AND attname=expected.child_column AND NOT attisdropped)
                      ]::SMALLINT[]
                      AND constraint_definition.confkey=ARRAY[
                          (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='company_id' AND NOT attisdropped),
                          (SELECT attnum FROM pg_attribute WHERE attrelid='tasks'::regclass AND attname='id' AND NOT attisdropped)
                      ]::SMALLINT[]
                      AND constraint_definition.confdeltype='c'
                      AND NOT constraint_definition.condeferrable AS definition_compatible
               FROM expected
               JOIN pg_constraint constraint_definition
                 ON constraint_definition.conrelid='task_dependencies'::regclass
                AND constraint_definition.conname=expected.constraint_name
               ORDER BY expected.constraint_name"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(constraints.len(), 2);
        assert!(
            constraints
                .iter()
                .all(|(_, validated, compatible)| *validated && *compatible),
            "a clean install must leave both exact tenant constraints validated: {constraints:?}"
        );
        let status: Vec<(bool, bool, i64)> = sqlx::query_as(
            r#"SELECT definition_compatible,validated,violation_count
               FROM task_dependency_tenant_integrity_status
               ORDER BY constraint_name"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(status, vec![(true, true, 0), (true, true, 0)]);
    }

    async fn remove_dependency_integrity_objects(pool: &sqlx::PgPool) {
        sqlx::raw_sql(
            r#"DROP VIEW IF EXISTS task_dependency_tenant_integrity_status;
               DROP VIEW IF EXISTS task_dependency_tenant_violations;
               ALTER TABLE task_dependencies
                   DROP CONSTRAINT IF EXISTS task_dependencies_task_tenant_fk;
               ALTER TABLE task_dependencies
                   DROP CONSTRAINT IF EXISTS task_dependencies_depends_tenant_fk;"#,
        )
        .execute(pool)
        .await
        .expect("remove tenant-integrity objects");
    }

    fn governance_integrity_migration() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("migrations/20260713210000__governance_security_integrity.sql"),
        )
        .expect("read governance integrity migration")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invalid_legacy_edges_keep_a_committed_audit_surface_before_validation(
        pool: sqlx::PgPool,
    ) {
        remove_dependency_integrity_objects(&pool).await;
        let company_a: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('upgrade-a','Upgrade A') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let company_b: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('upgrade-b','Upgrade B') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_a: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'A',1) RETURNING id",
        )
        .bind(company_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_b: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'B',1) RETURNING id",
        )
        .bind(company_b)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'legacy')",
        )
        .bind(company_a)
        .bind(task_a)
        .bind(task_b)
        .execute(&pool)
        .await
        .expect("seed historical cross-tenant edge");

        sqlx::raw_sql(&governance_integrity_migration())
            .execute(&pool)
            .await
            .expect("the audit/NOT VALID installation stage must commit despite legacy violations");
        let violations: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_dependency_tenant_violations")
                .fetch_one(&pool)
                .await
                .expect("durable remediation inventory");
        assert_eq!(violations, 1);
        let validated: Vec<bool> = sqlx::query_scalar(
            r#"SELECT convalidated FROM pg_constraint
               WHERE conrelid='task_dependencies'::regclass
                 AND conname IN ('task_dependencies_task_tenant_fk',
                                 'task_dependencies_depends_tenant_fk')
               ORDER BY conname"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(validated, vec![false, false]);

        let validation_sql = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("migrations/20260713211000__validate_task_dependency_tenant_integrity.sql"),
        )
        .expect("a separately transactional validation migration must exist");
        let validation = sqlx::raw_sql(&validation_sql).execute(&pool).await;
        assert!(validation.is_err(), "invalid legacy data must block proof");
        let still_visible: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_dependency_tenant_violations")
                .fetch_one(&pool)
                .await
                .expect("audit view survives failed validation transaction");
        assert_eq!(still_visible, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn same_named_wrong_constraints_are_rejected_instead_of_certified(pool: sqlx::PgPool) {
        remove_dependency_integrity_objects(&pool).await;
        sqlx::raw_sql(
            r#"ALTER TABLE task_dependencies
                   ADD CONSTRAINT task_dependencies_task_tenant_fk CHECK (true) NOT VALID;
               ALTER TABLE task_dependencies
                   ADD CONSTRAINT task_dependencies_depends_tenant_fk CHECK (true) NOT VALID;"#,
        )
        .execute(&pool)
        .await
        .expect("seed drifted same-named constraints");

        let result = sqlx::raw_sql(&governance_integrity_migration())
            .execute(&pool)
            .await;
        assert!(
            result.is_err(),
            "same-named CHECK constraints must never be accepted as tenant FKs"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn same_named_wrong_supporting_index_is_rejected(pool: sqlx::PgPool) {
        remove_dependency_integrity_objects(&pool).await;
        // Current tenant-scoped task FKs depend on this index; detach every
        // dependent constraint so the drifted same-named index can be seeded
        // for the drift-guard check. SQLx gives this test an isolated database,
        // so these fixture-only drops cannot escape the test database.
        // Derive the dependent foreign keys from the catalog rather than
        // listing them. A hand-written list silently goes stale the moment
        // anyone adds an FK against tasks(company_id,id) — and it had, so this
        // fixture failed with "cannot drop index ... other objects depend on
        // it" for eleven constraints that were added after the list was
        // written. The failure looked like a drift-guard regression and was
        // really just fixture rot, which is the worst kind of red test.
        sqlx::raw_sql(
            r#"DO $$
               DECLARE dependent record;
               BEGIN
                   FOR dependent IN
                       SELECT c.conrelid::regclass AS table_name, c.conname
                         FROM pg_constraint c
                        WHERE c.contype = 'f'
                          AND c.conindid = 'uq_tasks_company_id_id'::regclass
                   LOOP
                       EXECUTE format(
                           'ALTER TABLE %s DROP CONSTRAINT %I',
                           dependent.table_name,
                           dependent.conname
                       );
                   END LOOP;
               END $$;
               DROP INDEX uq_tasks_company_id_id;
               CREATE UNIQUE INDEX uq_tasks_company_id_id ON tasks(id,company_id);"#,
        )
        .execute(&pool)
        .await
        .expect("seed drifted same-named supporting index");

        let result = sqlx::raw_sql(&governance_integrity_migration())
            .execute(&pool)
            .await;
        assert!(
            result.is_err(),
            "a same-named index with the wrong key order must not be trusted"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn same_named_wrong_idempotency_index_is_rejected(pool: sqlx::PgPool) {
        sqlx::raw_sql(
            r#"DROP INDEX uq_openapi_execution_idempotency;
               CREATE UNIQUE INDEX uq_openapi_execution_idempotency
                   ON company_tool_executions(company_id,tool_key,idempotency_key);"#,
        )
        .execute(&pool)
        .await
        .expect("seed drifted non-partial idempotency index");

        let result = sqlx::raw_sql(&governance_integrity_migration())
            .execute(&pool)
            .await;
        assert!(
            result.is_err(),
            "a same-named index without the required predicate must not be trusted"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governance_integrity_upgrade_backfills_live_rerun_claims(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('upgrade-claim','Upgrade Claim') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Claim task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,actor,prompt_hash,outcome) VALUES($1,'worker','upgrade-claim','success') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let promotion_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO trace_skill_promotions
               (company_id,trace_id,proposed_skill_slug,proposed_by,re_run_task_id,re_run_claimed_at)
               VALUES($1,$2,'upgrade-claim','worker',$3,NULL) RETURNING id"#,
        )
        .bind(company_id)
        .bind(trace_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::raw_sql(&governance_integrity_migration())
            .execute(&pool)
            .await
            .expect("re-run the idempotent installation stage");
        let claimed_at_present: bool = sqlx::query_scalar(
            "SELECT re_run_claimed_at IS NOT NULL FROM trace_skill_promotions WHERE id=$1",
        )
        .bind(promotion_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            claimed_at_present,
            "live legacy claims need a recovery lease"
        );
    }

    fn proposal_body(secret: &str) -> CreateTraceSkillProposalBody {
        CreateTraceSkillProposalBody {
            skill_slug: "trace-governance".to_string(),
            name: Some(format!("Repair {secret}")),
            description: Some(format!("Description contains {secret}")),
            body: Some(format!("Skill body contains {secret}")),
            memory_title: Some(format!("Memory {secret}")),
            memory_body: Some(format!("Remember {secret}")),
            memory_tags: vec!["trace".to_string(), secret.to_string()],
            proposed_by: Some("trace2skill".to_string()),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proposal_trace_lookup_database_failure_is_not_reported_as_not_found(
        pool: sqlx::PgPool,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies(slug,display_name) VALUES('trace-lookup-db-error','Trace Lookup DB Error') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query("ALTER TABLE agent_run_traces RENAME COLUMN company_id TO broken_company_id")
            .execute(&pool)
            .await
            .expect("break only the proposal trace lookup");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-lookup-db-error"),
            Some(pool),
        );

        let error = create_trace_skill_proposal(
            State(state),
            Path((company_id, Uuid::new_v4())),
            HeaderMap::new(),
            Json(proposal_body("safe")),
        )
        .await
        .expect_err("database failure must not masquerade as a missing trace");

        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn trace_mutations_require_the_public_trace_promotion_delegation_when_enforced(
        pool: sqlx::PgPool,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('trace-delegation','Trace Delegation',
                       '{"work_package_policy":{"enforce_delegation":true}}')
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let owner_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'worker','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsmp_trace_delegation_worker_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES ($1,'worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
        let trace_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_run_traces (company_id,actor,prompt_hash,outcome) VALUES ($1,'worker','trace-delegation','success') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-delegation"),
            Some(pool.clone()),
        );

        let denied = create_trace_skill_proposal(
            State(state.clone()),
            Path((company_id, trace_id)),
            headers.clone(),
            Json(proposal_body("safe")),
        )
        .await
        .expect_err("unscoped trace mutation must be denied");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);

        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'owner','worker',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TRACE_PROMOTION)
        .bind(owner_id)
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();

        let allowed = create_trace_skill_proposal(
            State(state),
            Path((company_id, trace_id)),
            headers.clone(),
            Json(proposal_body("safe")),
        )
        .await
        .expect("the public trace promotion delegation must cover trace mutations")
        .0;
        assert_eq!(
            allowed["governance"]["scope"],
            super::super::work_package_governance::SCOPE_TRACE_PROMOTION
        );
        assert_eq!(allowed["governance"]["delegation"]["mode"], "delegated");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proposal_redacts_free_text_before_persistence(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('trace-governance', 'Trace Governance') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO agent_run_traces
               (company_id, actor, prompt_hash, outcome)
               VALUES ($1, 'trace2skill', 'test', 'success') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-governance"),
            Some(pool.clone()),
        );
        let secret = "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";

        // tbh.1 fail-closed default: proposals need a governed principal; the
        // "unverified but labeled" mode this test used to pin was removed.
        let principal_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'trace2skill','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let proposal_token = "hsm_principal_trace_governance_test";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES ($1,'trace2skill',$2,'test','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            proposal_token,
        ))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        let grantor_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'delegation-root','owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root','trace2skill',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TRACE_PROMOTION)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut proposal_headers = axum::http::HeaderMap::new();
        proposal_headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            proposal_token.parse().unwrap(),
        );

        let response = create_trace_skill_proposal(
            State(state),
            Path((company_id, trace_id)),
            proposal_headers,
            Json(proposal_body(secret)),
        )
        .await
        .expect("proposal created")
        .0;
        assert_eq!(
            response["governance"]["identity"]["actor_kind"],
            json!("registered_agent")
        );
        assert!(
            !response.to_string().contains(secret),
            "the API response must not reintroduce caller-supplied secrets"
        );

        let persisted: Value = sqlx::query_scalar::<_, SqlxJson<Value>>(
            r#"SELECT jsonb_build_object(
                   'promotion', to_jsonb(tsp),
                   'events', COALESCE((SELECT jsonb_agg(to_jsonb(e))
                                       FROM governance_events e
                                       WHERE e.company_id = tsp.company_id
                                         AND e.subject_id = tsp.id::text), '[]'::jsonb)
               )
               FROM trace_skill_promotions tsp
               WHERE tsp.company_id = $1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .0;
        assert!(
            !persisted.to_string().contains(secret),
            "proposal text must be redacted before its later memory/skill derivation"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn one_successful_task_cannot_promote_a_skill(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('trace-evidence-one','Trace evidence one') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Evidence task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,task_id,actor,prompt_hash,outcome,skill_snapshot_slug,skill_snapshot_body_hash) VALUES($1,$2,'worker','one-evidence','success','repeatable-skill',encode(sha256('exact candidate body'::bytea),'hex')) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let promotion_id: Uuid = sqlx::query_scalar(
            "INSERT INTO trace_skill_promotions(company_id,trace_id,proposed_skill_slug,proposed_name,proposed_description,proposed_body) VALUES($1,$2,'repeatable-skill','Repeatable skill','Repeated evidence candidate','exact candidate body') RETURNING id",
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let authority = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool, company_id, "operator", "owner",
        )
        .await;
        let token = authority.principal_token;
        // The proposer must be a *different* principal from the verifier:
        // activation enforces four-eyes with
        // `trace_skill_separate_verifier_required`, comparing the receipt's
        // principal id against the verifying token's. Seeding the receipt
        // against `operator` (the verifier below) trades the missing-receipt
        // refusal for a same-principal refusal.
        let proposer_agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'trace2skill','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let proposer_token_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'trace2skill',$2,'test','company_agent',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            "hsm_trace_evidence_one_proposer_token",
        ))
        .bind(proposer_agent_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        // Activation requires an immutable authenticated proposer receipt: the
        // propose route writes a `trace_skill_proposed` governance event whose
        // payload carries the proposer's principal token id, and activation
        // joins against it. This fixture inserts the promotion row directly, so
        // without seeding that receipt the request is refused with
        // `trace_skill_proposer_principal_id_required` long before the
        // re-run/binding rule under test is reached.
        sqlx::query(
            r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
               VALUES($1,'trace2skill','trace_skill_proposed','trace_skill_promotion',$2,
                      jsonb_build_object('governance',
                          jsonb_build_object('principal_token_id',$3::text)),
                      'medium','system')"#,
        )
        .bind(company_id)
        .bind(promotion_id.to_string())
        .bind(proposer_token_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-evidence-one"),
            Some(pool.clone()),
        );
        let error = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(VerifyTraceSkillPromotionBody {
                decision: "approve".into(),
                verifier: Some("operator".into()),
                notes: None,
                require_re_run_success: Some(false),
                regression_eval_run_id: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.0,
            StatusCode::CONFLICT,
            "refusal body: {}",
            error.1 .0
        );
        assert_eq!(error.1 .0["error"], json!("re-run required before approve"));

        let approve = |regression_eval_run_id| VerifyTraceSkillPromotionBody {
            decision: "approve".into(),
            verifier: Some("operator".into()),
            notes: None,
            require_re_run_success: Some(false),
            regression_eval_run_id,
        };
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at,finished_at) VALUES($1,$2,'hsm','success',now(),now()) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let rerun_trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,task_id,run_id,actor,prompt_hash,outcome) VALUES($1,$2,$3,'worker','exact-rerun','success') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE trace_skill_promotions SET re_run_task_id=$2,re_run_expected_run_id=$3,re_run_trace_id=$4,re_run_outcome='success',re_run_at=now() WHERE id=$1",
        )
        .bind(promotion_id)
        .bind(task_id)
        .bind(run_id)
        .bind(rerun_trace_id)
        .execute(&pool)
        .await
        .unwrap();

        // A successful rerun of the right task/run still proves nothing about
        // candidate exposure when its host snapshot is absent.
        let missing_snapshot = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(None)),
        )
        .await
        .unwrap_err();
        assert_eq!(
            missing_snapshot.1 .0["code"],
            json!("trace_rerun_exact_binding_required")
        );
        let refusal_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='trace_skill_promotion_refused' AND payload->'detail'->>'code'='trace_rerun_exact_binding_required'",
        ).bind(company_id).bind(promotion_id.to_string()).fetch_one(&pool).await.unwrap();
        assert_eq!(
            refusal_count, 1,
            "candidate exposure refusal must survive the rolled-back approval transaction"
        );
        // Record a new immutable observed rerun, rather than editing history.
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at,finished_at) VALUES($1,$2,'hsm','success',now(),now()) RETURNING id",
        ).bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
        let rerun_trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,task_id,run_id,actor,prompt_hash,outcome,skill_snapshot_slug,skill_snapshot_body_hash) VALUES($1,$2,$3,'worker','candidate-rerun','success','repeatable-skill',$4) RETURNING id",
        ).bind(company_id).bind(task_id).bind(run_id).bind(skill_body_digest("exact candidate body")).fetch_one(&pool).await.unwrap();
        sqlx::query("UPDATE trace_skill_promotions SET re_run_expected_run_id=$2,re_run_trace_id=$3 WHERE id=$1")
            .bind(promotion_id).bind(run_id).bind(rerun_trace_id).execute(&pool).await.unwrap();

        let one_evidence = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(None)),
        )
        .await
        .unwrap_err();
        assert_eq!(
            one_evidence.1 .0["code"],
            json!("trace_skill_distinct_task_evidence_required")
        );

        let mut additional_tasks = Vec::new();
        for display_number in 2..=3 {
            let evidence_task_id: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,display_number) VALUES($1,$2,$3) RETURNING id",
            )
            .bind(company_id)
            .bind(format!("Evidence task {display_number}"))
            .bind(display_number)
            .fetch_one(&pool)
            .await
            .unwrap();
            additional_tasks.push(evidence_task_id);
            let evidence_trace_id: Uuid = sqlx::query_scalar(
                "INSERT INTO agent_run_traces(company_id,task_id,actor,prompt_hash,outcome,skill_snapshot_slug,skill_snapshot_body_hash) VALUES($1,$2,'worker',$3,'success','repeatable-skill',repeat('b',64)) RETURNING id",
            )
            .bind(company_id)
            .bind(evidence_task_id)
            .bind(format!("evidence-{display_number}"))
            .fetch_one(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO trace_skill_promotions(company_id,trace_id,proposed_skill_slug,proposed_body) VALUES($1,$2,'repeatable-skill','exact candidate body')",
            )
            .bind(company_id)
            .bind(evidence_trace_id)
            .execute(&pool)
            .await
            .unwrap();
        }

        let wrong_revision_evidence = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(None)),
        )
        .await
        .unwrap_err();
        assert_eq!(
            wrong_revision_evidence.1 .0["code"],
            json!("trace_skill_distinct_task_evidence_required")
        );
        assert_eq!(
            wrong_revision_evidence.1 .0["observed_task_count"],
            json!(1),
            "matching proposal text must not launder traces that observed a different revision"
        );
        for evidence_task_id in additional_tasks {
            let evidence_trace_id: Uuid = sqlx::query_scalar(
                "INSERT INTO agent_run_traces(company_id,task_id,actor,prompt_hash,outcome,skill_snapshot_slug,skill_snapshot_body_hash) VALUES($1,$2,'worker','candidate-exposed','success','repeatable-skill',$3) RETURNING id",
            ).bind(company_id).bind(evidence_task_id).bind(skill_body_digest("exact candidate body")).fetch_one(&pool).await.unwrap();
            sqlx::query("INSERT INTO trace_skill_promotions(company_id,trace_id,proposed_skill_slug,proposed_body) VALUES($1,$2,'repeatable-skill','exact candidate body')")
                .bind(company_id).bind(evidence_trace_id).execute(&pool).await.unwrap();
        }

        let eval_required = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(None)),
        )
        .await
        .unwrap_err();
        assert_eq!(
            eval_required.1 .0["code"],
            json!("trace_skill_regression_eval_required")
        );

        let digest = skill_body_digest("exact candidate body");
        let eval_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_eval_runs
               (company_id,candidate,n_tasks,passed,skill_slug,skill_version,summary)
               VALUES($1,'trace-skill-regression',3,true,'repeatable-skill',$2,'{}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&digest)
        .fetch_one(&pool)
        .await
        .unwrap();
        let unattributed = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(Some(eval_id))),
        )
        .await
        .unwrap_err();
        assert_eq!(
            unattributed.1 .0["code"],
            json!("trace_skill_regression_eval_not_attributable")
        );

        sqlx::query(
            "UPDATE company_eval_runs SET scorer_version='harness-v1',dataset_content_hash=$2,skill_version=$3 WHERE id=$1",
        )
        .bind(eval_id)
        .bind("a".repeat(64))
        .bind("b".repeat(64))
        .execute(&pool)
        .await
        .unwrap();
        let wrong_revision = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(Some(eval_id))),
        )
        .await
        .unwrap_err();
        assert_eq!(
            wrong_revision.1 .0["code"],
            json!("trace_skill_regression_eval_not_attributable")
        );
        sqlx::query(
            "UPDATE company_eval_runs SET skill_version=$2, model_id='probe-model-1', model_source='parity_probe' WHERE id=$1",
        )
            .bind(eval_id)
            .bind(&digest)
            .execute(&pool)
            .await
            .unwrap();
        let Json(verified) = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(approve(Some(eval_id))),
        )
        .await
        .unwrap();
        assert_eq!(verified["status"], json!("verified"));
        assert_eq!(verified["runtime_changed"], json!(false));
        assert_eq!(verified["evidence_task_count"], json!(3));
        let catalog_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_skills WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let memory_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            catalog_count, 0,
            "verification must not create selectable worker guidance"
        );
        assert_eq!(
            memory_count, 0,
            "verification must not create recalled memory"
        );
        lifecycle::tests::release_verified_candidate(
            &state,
            &pool,
            company_id,
            promotion_id,
            task_id,
            eval_id,
            &digest,
            headers,
        )
        .await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_trace_cannot_bypass_rerun_or_overwrite_existing_skill(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('trace-guard', 'Trace Guard') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO agent_run_traces (company_id, actor, prompt_hash, outcome)
               VALUES ($1,'worker','failed-trace','error') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let authority = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool, company_id, "operator", "owner",
        )
        .await;
        let principal_token = authority.principal_token;
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            principal_token.parse().unwrap(),
        );
        let promotion_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO trace_skill_promotions
               (company_id, trace_id, proposed_skill_slug, proposed_name, proposed_body,
                proposed_by, source_outcome)
               VALUES ($1,$2,'trusted-skill','replacement','malicious replacement','worker','error')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let proposer_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker','worker','active') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let proposer_token_id: Uuid = sqlx::query_scalar("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker',$2,'test','company_agent',$3) RETURNING id")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token("hsm_failed_trace_proposer"))
            .bind(proposer_id).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'worker','trace_skill_proposed','trace_skill_promotion',$2,jsonb_build_object('governance',jsonb_build_object('principal_token_id',$3::text)),'medium','system')")
            .bind(company_id).bind(promotion_id.to_string()).bind(proposer_token_id)
            .execute(&pool).await.unwrap();
        sqlx::query(
            r#"INSERT INTO company_skills (company_id, slug, name, body, skill_path, source)
               VALUES ($1,'trusted-skill','trusted','trusted body','manual://trusted','manual')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-guard"),
            Some(pool.clone()),
        );
        let result = verify_trace_skill_promotion(
            State(state),
            Path((company_id, promotion_id)),
            headers,
            Json(VerifyTraceSkillPromotionBody {
                decision: "approve".into(),
                verifier: Some("operator".into()),
                notes: None,
                require_re_run_success: Some(false),
                regression_eval_run_id: None,
            }),
        )
        .await;
        let refusal = result.unwrap_err();
        assert_eq!(refusal.0, StatusCode::CONFLICT);
        assert_eq!(refusal.1 .0["error"], "re-run required before approve");
        let stored: (String, String) = sqlx::query_as(
            "SELECT body, source FROM company_skills WHERE company_id=$1 AND slug='trusted-skill'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, ("trusted body".into(), "manual".into()));
    }

    /// Review finding AG-3: the owner/admin rank exemption for trace-promotion
    /// approval must exclude a model-backed agent even when its `role` reads
    /// `admin`. Delegation enforcement is disabled here so the earlier
    /// unscoped-bearer guard in `trace_governance_tx` does not itself refuse
    /// an undelegated principal before this gate is reached; the verifier
    /// holds no delegation for `company_os:trace_promotion`, so
    /// `delegated_approval` stays false and only `administrative_verifier`
    /// decides the outcome.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_verify_a_trace_promotion(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies(slug,display_name,metadata)
               VALUES('trace-model-admin-verify','Trace model admin verify',
                      '{"work_package_policy":{"enforce_delegation":false}}')
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces (company_id,actor,prompt_hash,outcome) VALUES ($1,'worker','model-admin-trace','error') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let promotion_id: Uuid = sqlx::query_scalar(
            "INSERT INTO trace_skill_promotions (company_id,trace_id,proposed_skill_slug) VALUES ($1,$2,'model-admin-reject-skill') RETURNING id",
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'model-admin','admin','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsm_trace_model_admin_verify_token";
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'model-admin',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-model-admin-verify"),
            Some(pool.clone()),
        );

        let error = verify_trace_skill_promotion(
            State(state.clone()),
            Path((company_id, promotion_id)),
            headers.clone(),
            Json(VerifyTraceSkillPromotionBody {
                decision: "reject".into(),
                verifier: Some("model-admin".into()),
                notes: None,
                require_re_run_success: Some(false),
                regression_eval_run_id: None,
            }),
        )
        .await
        .expect_err("a model-backed admin carries no trace-promotion approval authority");
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert_eq!(error.1 .0["code"], "approval_human_membership_required");

        let status: String =
            sqlx::query_scalar("SELECT status FROM trace_skill_promotions WHERE id=$1")
                .bind(promotion_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            status, "proposed",
            "the refused decision must not mutate the promotion"
        );
        let refusal_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='trace_skill_promotion_refused' AND payload->'detail'->>'code'='approval_human_membership_required'",
        )
        .bind(company_id)
        .bind(promotion_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            refusal_count, 1,
            "the model-backed admin's refusal must be receipted"
        );

        let authority = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "human-admin",
            "admin",
        )
        .await;
        let mut human_headers = HeaderMap::new();
        human_headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            authority.principal_token.parse().unwrap(),
        );
        let Json(rejected) = verify_trace_skill_promotion(
            State(state),
            Path((company_id, promotion_id)),
            human_headers,
            Json(VerifyTraceSkillPromotionBody {
                decision: "reject".into(),
                verifier: Some("human-admin".into()),
                notes: None,
                require_re_run_success: Some(false),
                regression_eval_run_id: None,
            }),
        )
        .await
        .expect("a human admin without a model adapter clears the approval gate");
        assert_eq!(rejected["status"], "rejected");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn authenticated_worker_cannot_approve_trace_promotion(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug,display_name) VALUES ('trace-worker-denied','Trace Worker Denied') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let principal_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents (company_id,name,role) VALUES ($1,'worker','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let token = "hsm_principal_trace_worker_test";
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'worker',$2,'test','company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(token))
            .bind(principal_id)
            .execute(&pool).await.unwrap();
        let trace_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_run_traces (company_id,actor,prompt_hash,outcome) VALUES ($1,'worker','worker-trace','success') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let promotion_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO trace_skill_promotions (company_id,trace_id,proposed_skill_slug,proposed_by) VALUES ($1,$2,'worker-skill','worker') RETURNING id",
        ).bind(company_id).bind(trace_id).fetch_one(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-trace-worker-denied"),
            Some(pool),
        );
        let result = verify_trace_skill_promotion(
            State(state),
            Path((company_id, promotion_id)),
            headers,
            Json(VerifyTraceSkillPromotionBody {
                decision: "approve".into(),
                verifier: Some("worker".into()),
                notes: None,
                require_re_run_success: None,
                regression_eval_run_id: None,
            }),
        )
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
    }
}
