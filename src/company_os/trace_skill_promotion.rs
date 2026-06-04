//! Trace-to-skill promotion bridge.
//!
//! A trace can propose a skill and optional memory row, but the proposal is
//! inert until a verifier approves promotion. The promoted skill is then visible
//! through the existing company_skills catalog read by worker context.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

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
}

#[derive(Deserialize)]
struct ReRunTraceSkillPromotionBody {
    task_id: Uuid,
    #[serde(default)]
    skill_slug: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

async fn list_trace_skill_promotions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(tsp)::jsonb
           FROM trace_skill_promotions tsp
           WHERE tsp.company_id = $1
           ORDER BY tsp.created_at DESC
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
               JOIN agent_run_traces art ON art.id = tsp.trace_id
               WHERE tsp.company_id = $1 AND tsp.status = 'proposed'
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
               JOIN agent_run_traces art ON art.id = tsp.trace_id
               WHERE tsp.company_id = $1
                 AND tsp.status = 'proposed'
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
    Json(body): Json<ReRunTraceSkillPromotionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let task_ok: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE id = $1 AND company_id = $2)")
            .bind(body.task_id)
            .bind(company_id)
            .fetch_one(pool)
            .await
            .map_err(db_err)?;
    if !task_ok {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "task not found for company"})),
        ));
    }

    let updated = sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET re_run_task_id = $3,
               re_run_trace_id = NULL,
               re_run_outcome = NULL,
               re_run_at = NULL,
               updated_at = now()
           WHERE id = $1 AND company_id = $2 AND status = 'proposed'"#,
    )
    .bind(promotion_id)
    .bind(company_id)
    .bind(body.task_id)
    .execute(pool)
    .await
    .map_err(db_err)?;

    if updated.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "promotion not found or not in proposed status"})),
        ));
    }

    let skill_slug = body
        .skill_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let worker_body = super::ExecuteTaskWorkerBody {
        actor: body.actor.clone(),
        prompt: None,
        skill_slug,
        ralph_iterations: None,
        risk_level: None,
        backend: None,
        worker_lane: None,
    };

    let _ =
        super::post_execute_task_worker(State(st.clone()), Path(body.task_id), Json(worker_body))
            .await
            .map_err(|(code, j)| (code, j))?;

    Ok(Json(json!({
        "trace_skill_promotion_id": promotion_id,
        "re_run_task_id": body.task_id,
        "started": true,
        "message": "execute-worker started; re_run_outcome updates when the task trace flushes",
    })))
}

async fn create_trace_skill_proposal(
    State(st): State<ConsoleState>,
    Path((company_id, trace_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<CreateTraceSkillProposalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let trace_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_run_traces WHERE id = $1 AND company_id = $2)",
    )
    .bind(trace_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(false);
    if !trace_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "trace not found"})),
        ));
    }

    let skill_slug = clean_required("skill_slug", &body.skill_slug)?;
    let proposed_by = clean_actor(body.proposed_by.as_deref(), "trace2skill");
    let name = body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(skill_slug);
    let description = clean_optional(body.description.as_deref());
    let skill_body = clean_optional(body.body.as_deref());
    let memory_title = body
        .memory_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let memory_body = body
        .memory_body
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut tx = pool.begin().await.map_err(db_err)?;
    let promotion_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_skill_promotions
           (company_id, trace_id, proposed_skill_slug, proposed_name, proposed_description,
            proposed_body, proposed_memory_title, proposed_memory_body, proposed_memory_tags,
            proposed_by)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .bind(skill_slug)
    .bind(name)
    .bind(description)
    .bind(skill_body)
    .bind(memory_title)
    .bind(memory_body)
    .bind(clean_tags(body.memory_tags))
    .bind(&proposed_by)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'trace_skill_proposed', 'trace_skill_promotion', $3, $4, 'medium')"#,
    )
    .bind(company_id)
    .bind(&proposed_by)
    .bind(promotion_id.to_string())
    .bind(SqlxJson(json!({
        "trace_id": trace_id,
        "skill_slug": skill_slug,
        "activation": "none"
    })))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "trace_skill_promotion_id": promotion_id,
        "status": "proposed",
        "activation": "none"
    })))
}

async fn verify_trace_skill_promotion(
    State(st): State<ConsoleState>,
    Path((company_id, promotion_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<VerifyTraceSkillPromotionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let verifier = clean_actor(body.verifier.as_deref(), "operator");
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
        proposed_memory_title: Option<String>,
        proposed_memory_body: Option<String>,
        proposed_memory_tags: Vec<String>,
        status: String,
        re_run_task_id: Option<Uuid>,
        re_run_outcome: Option<String>,
        source_outcome: String,
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    let row = sqlx::query_as::<_, PromotionRow>(
        r#"SELECT trace_id, proposed_skill_slug, proposed_name, proposed_description,
                  proposed_body, proposed_memory_title, proposed_memory_body,
                  proposed_memory_tags, status, re_run_task_id, re_run_outcome, source_outcome
           FROM trace_skill_promotions
           WHERE id = $1 AND company_id = $2
           FOR UPDATE"#,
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
    if row.status != "proposed" {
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
        .bind(body.notes.as_deref())
        .bind(promotion_id)
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

        record_event(
            &mut tx,
            company_id,
            &verifier,
            promotion_id,
            "trace_skill_rejected",
            json!({ "trace_id": row.trace_id }),
        )
        .await?;
        tx.commit().await.map_err(db_err)?;
        return Ok(Json(
            json!({ "trace_skill_promotion_id": promotion_id, "status": "rejected" }),
        ));
    }

    let require_re_run = body
        .require_re_run_success
        .unwrap_or(row.source_outcome != "success");
    if require_re_run {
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
    }

    let skill_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_skills
           (company_id, slug, name, description, body, skill_path, source)
           VALUES ($1, $2, $3, $4, $5, $6, 'trace2skill')
           ON CONFLICT (company_id, slug) DO UPDATE SET
             name = EXCLUDED.name,
             description = EXCLUDED.description,
             body = EXCLUDED.body,
             skill_path = EXCLUDED.skill_path,
             source = EXCLUDED.source,
             updated_at = now()
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&row.proposed_skill_slug)
    .bind(&row.proposed_name)
    .bind(&row.proposed_description)
    .bind(&row.proposed_body)
    .bind(format!("trace2skill://{}", row.trace_id))
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    let memory_embed = if let (Some(title), Some(body)) = (
        row.proposed_memory_title.as_deref(),
        row.proposed_memory_body.as_deref(),
    ) {
        let mut mem_req = super::memory_arbitrator::MemoryWriteRequest::trace2skill_promotion(
            company_id,
            title.to_string(),
            body.to_string(),
            row.proposed_memory_tags.clone(),
            &verifier,
        );
        let id = super::memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
            .await
            .map_err(db_err)?;
        Some((id, mem_req.title, mem_req.body))
    } else {
        None
    };
    let memory_id = memory_embed.as_ref().map(|(id, _, _)| *id);

    sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET status = 'promoted', verifier = $1, verifier_notes = $2,
               verified_at = now(), promoted_skill_id = $3, promoted_memory_id = $4,
               updated_at = now()
           WHERE id = $5 AND company_id = $6"#,
    )
    .bind(&verifier)
    .bind(body.notes.as_deref())
    .bind(skill_id)
    .bind(memory_id)
    .bind(promotion_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;

    record_event(
        &mut tx,
        company_id,
        &verifier,
        promotion_id,
        "trace_skill_promoted",
        json!({
            "trace_id": row.trace_id,
            "skill_id": skill_id,
            "memory_id": memory_id,
            "skill_slug": row.proposed_skill_slug
        }),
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
        "memory_id": memory_id
    })))
}

async fn record_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    promotion_id: Uuid,
    action: &str,
    payload: Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, $3, 'trace_skill_promotion', $4, $5, 'high')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(promotion_id.to_string())
    .bind(SqlxJson(payload))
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
