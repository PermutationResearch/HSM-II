//! Workflow state machine — Problem 1: process state as first-class citizen.
//!
//! An orchestrator runs jobs.  This is different: it maintains a durable,
//! queryable model of *where a workflow is* across multi-day, multi-agent
//! processes.  Every workflow has a phase, a current actor, a description of
//! what it's waiting for, and a full transition history.
//!
//! # Phases
//!
//! ```text
//! created → planning → executing ──→ awaiting_human → executing (loop)
//!                                 ↘→ reviewing → complete
//!               (any phase) → failed
//! ```
//!
//! # Routes
//!
//! | Method | Path | Purpose |
//! |--------|------|---------|
//! | POST | `…/workflows` | Create a workflow |
//! | GET  | `…/workflows` | List (filter by phase, held_by) |
//! | GET  | `…/workflows/inbox` | All awaiting_human — the human's queue |
//! | GET  | `…/workflows/:id` | Get current state + recent transitions |
//! | POST | `…/workflows/:id/transition` | Advance to next phase |
//! | POST | `…/workflows/:id/assign` | Assign to agent or user |
//! | POST | `…/workflows/:wf_id/child` | Spawn a child workflow |

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

// ── Router ────────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workflows",
            get(list_workflows).post(create_workflow),
        )
        .route(
            "/api/company/companies/:company_id/workflows/inbox",
            get(workflow_inbox),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id",
            get(get_workflow),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/transition",
            post(transition_workflow),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/assign",
            post(assign_workflow),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/child",
            post(create_child_workflow),
        )
}

// ── Types ─────────────────────────────────────────────────────────────────────

/// Valid phases and the transitions allowed from each.
const TRANSITIONS: &[(&str, &[&str])] = &[
    ("created", &["planning", "failed"]),
    ("planning", &["executing", "awaiting_human", "failed"]),
    (
        "executing",
        &["awaiting_human", "reviewing", "complete", "failed"],
    ),
    ("awaiting_human", &["executing", "planning", "failed"]),
    ("reviewing", &["complete", "executing", "failed"]),
    ("complete", &[]),
    ("failed", &[]),
];

fn allowed_transitions(phase: &str) -> Vec<String> {
    TRANSITIONS
        .iter()
        .find(|(p, _)| *p == phase)
        .map(|(_, ts)| ts.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default()
}

fn validate_transition(from: &str, to: &str) -> bool {
    TRANSITIONS
        .iter()
        .find(|(p, _)| *p == from)
        .map(|(_, ts)| ts.contains(&to))
        .unwrap_or(false)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct WorkflowRow {
    id: Uuid,
    company_id: Uuid,
    workflow_key: String,
    title: String,
    phase: String,
    step_kind: Option<String>,
    step_data: SqlxJson<Value>,
    held_by: Option<String>,
    awaiting: Option<String>,
    allowed_transitions: Vec<String>,
    parent_workflow_id: Option<Uuid>,
    meta: SqlxJson<Value>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
    failed_reason: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct TransitionRow {
    id: Uuid,
    from_phase: String,
    to_phase: String,
    triggered_by: Option<String>,
    trigger_kind: String,
    notes: Option<String>,
    created_at: String,
}

// ── Create ────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct CreateWorkflowBody {
    title: String,
    #[serde(default)]
    workflow_key: Option<String>,
    #[serde(default)]
    step_kind: Option<String>,
    #[serde(default)]
    step_data: Option<Value>,
    #[serde(default)]
    held_by: Option<String>,
    #[serde(default)]
    awaiting: Option<String>,
    #[serde(default)]
    meta: Option<Value>,
    #[serde(default)]
    parent_workflow_id: Option<Uuid>,
}

async fn create_workflow(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateWorkflowBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let title = body.title.trim().to_string();
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }

    let workflow_key = body
        .workflow_key
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "wf-{}",
                Uuid::new_v4().to_string().split('-').next().unwrap_or("x")
            )
        });

    let transitions = allowed_transitions("created");

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let row = sqlx::query_as::<_, WorkflowRow>(
        r#"INSERT INTO company_workflow_states
               (company_id, workflow_key, title, phase, step_kind, step_data, held_by,
                awaiting, allowed_transitions, parent_workflow_id, meta)
           VALUES ($1,$2,$3,'created',$4,$5,$6,$7,$8,$9,$10)
           RETURNING id, company_id, workflow_key, title, phase, step_kind, step_data,
                     held_by, awaiting, allowed_transitions, parent_workflow_id, meta,
                     completed_at, failed_reason, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&workflow_key)
    .bind(&title)
    .bind(body.step_kind.as_deref())
    .bind(SqlxJson(body.step_data.unwrap_or_else(|| json!({}))))
    .bind(body.held_by.as_deref())
    .bind(body.awaiting.as_deref())
    .bind(&transitions)
    .bind(body.parent_workflow_id)
    .bind(SqlxJson(body.meta.unwrap_or_else(|| json!({}))))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        let msg = e.to_string();
        if msg.contains("uq") || msg.contains("unique") {
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": "workflow_key already exists for this company" })),
            )
        } else {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": msg })),
            )
        }
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_created",
        "workflow_state",
        &row.id.to_string(),
        json!({
            "workflow_key": &row.workflow_key,
            "phase": &row.phase,
            "parent_workflow_id": row.parent_workflow_id,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "workflow": row }))))
}

// ── List + inbox ──────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default)]
    phase: Option<String>,
    #[serde(default)]
    held_by: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_workflows(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);

    let rows = sqlx::query_as::<_, WorkflowRow>(
        r#"SELECT id, company_id, workflow_key, title, phase, step_kind, step_data,
                  held_by, awaiting, allowed_transitions, parent_workflow_id, meta,
                  completed_at, failed_reason, created_at::text, updated_at::text
           FROM company_workflow_states
           WHERE company_id = $1
             AND ($2::text IS NULL OR phase = $2)
             AND ($3::text IS NULL OR held_by = $3)
           ORDER BY updated_at DESC
           LIMIT $4"#,
    )
    .bind(company_id)
    .bind(q.phase.as_deref())
    .bind(q.held_by.as_deref())
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({ "workflows": rows, "count": rows.len() })))
}

/// The human's inbox — all workflows in `awaiting_human` phase.
/// This is the key affordance for "context engineering the user":
/// the OS surfaces exactly what requires human judgment, pre-sorted.
async fn workflow_inbox(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);

    let rows = sqlx::query_as::<_, WorkflowRow>(
        r#"SELECT id, company_id, workflow_key, title, phase, step_kind, step_data,
                  held_by, awaiting, allowed_transitions, parent_workflow_id, meta,
                  completed_at, failed_reason, created_at::text, updated_at::text
           FROM company_workflow_states
           WHERE company_id = $1
             AND phase = 'awaiting_human'
             AND ($2::text IS NULL OR held_by = $2)
           ORDER BY updated_at ASC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(q.held_by.as_deref())
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({
        "inbox": rows,
        "count": rows.len(),
        "note": "These workflows are paused and require human judgment to proceed."
    })))
}

// ── Get ───────────────────────────────────────────────────────────────────────

async fn get_workflow(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let row = sqlx::query_as::<_, WorkflowRow>(
        r#"SELECT id, company_id, workflow_key, title, phase, step_kind, step_data,
                  held_by, awaiting, allowed_transitions, parent_workflow_id, meta,
                  completed_at, failed_reason, created_at::text, updated_at::text
           FROM company_workflow_states
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(workflow_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "workflow not found" })),
        ));
    };

    // Include recent transition history
    let transitions = sqlx::query_as::<_, TransitionRow>(
        r#"SELECT id, from_phase, to_phase, triggered_by, trigger_kind, notes, created_at::text
           FROM company_workflow_transitions
           WHERE workflow_id = $1
           ORDER BY created_at DESC
           LIMIT 20"#,
    )
    .bind(workflow_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    // Include child count
    let child_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_workflow_states WHERE parent_workflow_id = $1",
    )
    .bind(workflow_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({
        "workflow": row,
        "transition_history": transitions,
        "child_count": child_count,
    })))
}

// ── Transition ────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct TransitionBody {
    to_phase: String,
    #[serde(default)]
    triggered_by: Option<String>,
    #[serde(default)]
    trigger_kind: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    step_kind: Option<String>,
    #[serde(default)]
    step_data: Option<Value>,
    #[serde(default)]
    awaiting: Option<String>,
    #[serde(default)]
    held_by: Option<String>,
}

async fn transition_workflow(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<TransitionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let to_phase = body.to_phase.trim().to_ascii_lowercase();
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let current_phase: Option<String> = sqlx::query_scalar(
        "SELECT phase FROM company_workflow_states WHERE id = $1 AND company_id = $2",
    )
    .bind(workflow_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let Some(from_phase) = current_phase else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "workflow not found" })),
        ));
    };

    if !validate_transition(&from_phase, &to_phase) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "error": format!("transition from '{from_phase}' to '{to_phase}' is not allowed"),
                "allowed": allowed_transitions(&from_phase),
            })),
        ));
    }

    let new_transitions = allowed_transitions(&to_phase);
    let completed_at = if to_phase == "complete" {
        Some(chrono::Utc::now())
    } else {
        None
    };

    let row = sqlx::query_as::<_, WorkflowRow>(
        r#"UPDATE company_workflow_states
           SET phase               = $3,
               step_kind           = COALESCE($4, step_kind),
               step_data           = COALESCE($5, step_data),
               awaiting            = $6,
               held_by             = COALESCE($7, held_by),
               allowed_transitions = $8,
               completed_at        = $9,
               failed_reason       = CASE WHEN $3 = 'failed' THEN $10 ELSE NULL END,
               updated_at          = NOW()
           WHERE id = $1 AND company_id = $2
           RETURNING id, company_id, workflow_key, title, phase, step_kind, step_data,
                     held_by, awaiting, allowed_transitions, parent_workflow_id, meta,
                     completed_at, failed_reason, created_at::text, updated_at::text"#,
    )
    .bind(workflow_id)
    .bind(company_id)
    .bind(&to_phase)
    .bind(body.step_kind.as_deref())
    .bind(body.step_data.as_ref().map(SqlxJson))
    .bind(body.awaiting.as_deref())
    .bind(body.held_by.as_deref())
    .bind(&new_transitions)
    .bind(completed_at)
    .bind(body.notes.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    // Record in transition history
    sqlx::query(
        r#"INSERT INTO company_workflow_transitions
               (workflow_id, from_phase, to_phase, triggered_by, trigger_kind, notes, step_data)
           VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
    )
    .bind(workflow_id)
    .bind(&from_phase)
    .bind(&to_phase)
    .bind(body.triggered_by.as_deref())
    .bind(body.trigger_kind.as_deref().unwrap_or("manual"))
    .bind(body.notes.as_deref())
    .bind(SqlxJson(
        json!({ "step_kind": body.step_kind, "awaiting": body.awaiting }),
    ))
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_transitioned",
        "workflow_state",
        &row.id.to_string(),
        json!({
            "from_phase": &from_phase,
            "to_phase": &to_phase,
            "trigger_kind": body.trigger_kind.as_deref().unwrap_or("manual"),
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(
        json!({ "workflow": row, "transitioned": { "from": from_phase, "to": to_phase } }),
    ))
}

// ── Assign ────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct AssignBody {
    /// agent_id/user_ref to assign, null to unassign, or omitted to preserve.
    #[serde(default, deserialize_with = "deserialize_optional_nullable_string")]
    held_by: Option<Option<String>>,
    #[serde(default)]
    awaiting: Option<String>,
}

fn deserialize_optional_nullable_string<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

async fn assign_workflow(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AssignBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let row = sqlx::query_as::<_, WorkflowRow>(
        r#"UPDATE company_workflow_states
           SET held_by    = CASE WHEN $3 THEN $4 ELSE held_by END,
               awaiting   = COALESCE($5, awaiting),
               updated_at = NOW()
           WHERE id = $1 AND company_id = $2
           RETURNING id, company_id, workflow_key, title, phase, step_kind, step_data,
                     held_by, awaiting, allowed_transitions, parent_workflow_id, meta,
                     completed_at, failed_reason, created_at::text, updated_at::text"#,
    )
    .bind(workflow_id)
    .bind(company_id)
    .bind(body.held_by.is_some())
    .bind(body.held_by.as_ref().and_then(Option::as_deref))
    .bind(body.awaiting.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "workflow not found" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_assigned",
        "workflow_state",
        &row.id.to_string(),
        json!({
            "held_by": &row.held_by,
            "awaiting": &row.awaiting,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({ "workflow": row })))
}

// ── Child workflow ────────────────────────────────────────────────────────────

async fn create_child_workflow(
    State(st): State<ConsoleState>,
    Path((company_id, parent_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(mut body): Json<CreateWorkflowBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    body.parent_workflow_id = Some(parent_id);
    create_workflow(
        State(st),
        Path(company_id),
        headers,
        Extension(admission),
        Json(body),
    )
    .await
}

/// Research-DAG janitor for the automation tick: a crashed or hard-dropped
/// research run settles its ledger row only after its own cancellation path
/// runs, so the row can sit in a live phase forever. Fail those rows closed
/// once they are well past any plausible research deadline (the plan ceiling
/// is minutes, the janitor waits 30), with a recorded reconciler transition.
pub(crate) async fn reconcile_stale_research_workflows(
    pool: &sqlx::PgPool,
) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let stale: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, phase FROM company_workflow_states
           WHERE step_kind = 'research_dag'
             AND phase IN ('created','planning','executing')
             AND updated_at < now() - interval '30 minutes'
           ORDER BY updated_at
           LIMIT 16
           FOR UPDATE SKIP LOCKED"#,
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut reconciled = 0u64;
    for (workflow_id, from_phase) in stale {
        sqlx::query(
            r#"UPDATE company_workflow_states
               SET phase = 'failed',
                   allowed_transitions = $2,
                   failed_reason = 'research reconciler: run abandoned in a live phase past its deadline',
                   updated_at = NOW()
               WHERE id = $1"#,
        )
        .bind(workflow_id)
        .bind(allowed_transitions("failed"))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            r#"INSERT INTO company_workflow_transitions
                   (workflow_id, from_phase, to_phase, triggered_by, trigger_kind, notes, step_data)
               VALUES ($1,$2,'failed','research-reconciler','automatic',
                       'stale research_dag row failed closed by the automation tick',
                       '{"step_kind":"research_dag"}'::jsonb)"#,
        )
        .bind(workflow_id)
        .bind(&from_phase)
        .execute(&mut *tx)
        .await?;
        reconciled += 1;
    }
    tx.commit().await?;
    Ok(reconciled)
}
