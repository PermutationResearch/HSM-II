//! Task CRUD, queue, checkout, spawn, and handoff HTTP handlers.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, patch, post},
    Json, Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
#[cfg(test)]
use sqlx::PgPool;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::security::validate_outbound_url;

use super::agents;
use super::flat_intake::{
    append_flat_bead_capability_refs, flat_intake_artifacts, TaskEnvelopeInput,
};
use super::http_api::{emit_task_event, enforce_runtime_budget_stop};
use super::http_goals::compute_goal_ancestry;
use super::http_governance::normalize_decision;
use super::no_db;
use super::reputation::{query_reputation, record_reputation_event};
use super::separate_verifier;
use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, hash_principal_token, redact_secret_text,
    redact_text, redact_value, require_company_agent_principal_tx, resolve_principal_tx,
    with_governance, PRINCIPAL_TOKEN_HEADER,
};

mod terminal_break_glass;
use terminal_break_glass::post_task_terminal_break_glass;
#[cfg(test)]
use terminal_break_glass::TerminalBreakGlassBody;

const TASK_MUTATION_SCOPE: &str = "company_os:tasks";
type ApiError = (StatusCode, Json<Value>);

fn task_db_err(error: sqlx::Error) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": error.to_string()})),
    )
}

async fn task_company_id_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
) -> Result<Uuid, ApiError> {
    // Task mutations commonly read-modify-write JSON or other row fields. Take
    // the exclusive lock at the first lookup so concurrent writers serialize
    // without a later SHARE -> UPDATE lock upgrade deadlock.
    sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1 FOR UPDATE")
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(task_db_err)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"task not found"})),
            )
        })
}

async fn task_company_id_unlocked_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
) -> Result<Uuid, ApiError> {
    sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(task_db_err)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"task not found"})),
            )
        })
}

async fn task_mutation_guard_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
    default_actor: &str,
) -> Result<(String, Value), ApiError> {
    // Take the canonical authority lock before resolving identity, matching the order the central
    // guard uses (company first). Every route reaching this helper is registered as handler-owned,
    // so the guard has already released its connection; the serialization it used to provide now
    // lives here, in the same transaction that performs the task mutation.
    super::http_api::lock_mutation_authority_tx(
        tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, auth) =
        resolve_principal_tx(tx, company_id, headers, claimed_actor, default_actor).await?;
    let governance =
        governance_context_tx(tx, company_id, &actor, TASK_MUTATION_SCOPE, auth.as_ref())
            .await
            .map_err(task_db_err)?;
    let unscoped = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(task_db_err)?
        && unscoped
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"delegation required","scope":TASK_MUTATION_SCOPE})),
        ));
    }
    Ok((actor, governance))
}

/// Refuse work assigned upward or sideways across the org chart.
///
/// [`task_mutation_guard_tx`] answers "may this principal mutate tasks at all"; it never
/// sees *who the work lands on*, so until now a builder could open a task owned by its
/// own manager and nothing objected. This closes that: an actor may direct itself or
/// anyone inside its `reports_to` subtree, and nothing else.
///
/// Two deliberate holes, both of which keep existing single-tier companies working
/// exactly as they do today:
///
///   * an actor that is not a company agent (a runtime binding, an operator token) is
///     not in the chart, so there is no subtree to bound it by and this does not apply.
///     Its authority is bounded by delegation scope, as before.
///   * an unattached agent — `reports_to IS NULL` and no reports — can still only target
///     itself, which is what it could reach before anyway.
///
/// The predicate lives in SQL (`company_agent_can_direct`) rather than here so the task
/// layer and the sub-delegation trigger cannot disagree about what "inside my subtree"
/// means.
async fn enforce_assignment_within_subtree_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    target: Option<&str>,
    field: &str,
) -> Result<(), ApiError> {
    let Some(target) = target.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(());
    };
    if target == actor {
        return Ok(());
    }

    let allowed: Option<bool> = sqlx::query_scalar(
        r#"SELECT company_agent_can_direct($1, actor.id, target.id)
             FROM company_agents actor
             JOIN company_agents target
               ON target.company_id = actor.company_id AND target.name = $3
            WHERE actor.company_id = $1 AND actor.name = $2"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(target)
    .fetch_optional(&mut **tx)
    .await
    .map_err(task_db_err)?;

    match allowed {
        // Both ends resolved to company agents and the chart says no.
        Some(false) => Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "work may only be assigned to yourself or someone who reports to you",
                "field": field,
                "actor": actor,
                "target": target,
            })),
        )),
        // Allowed, or one end is not in the chart at all — see the doc comment.
        _ => Ok(()),
    }
}

/// A task can always be escalated into the human queue by a governed worker,
/// but only an authenticated active owner/admin may release that gate or make
/// a direct authoritative state decision. A display name of "admin" is never
/// sufficient: the principal token and current Company OS role both bind the
/// decision to a human/operator identity.
async fn require_human_task_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<(), ApiError> {
    if governance.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"error":"authenticated owner/admin principal token required for task authority"}),
            ),
        ));
    }
    let is_owner_or_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin'))",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)?;
    if !is_owner_or_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"active owner/admin role required for task authority"})),
        ));
    }
    Ok(())
}

async fn task_mutation_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
    governance: &Value,
) -> Result<(), ApiError> {
    let origin = if matches!(
        governance.get("auth_mode").and_then(Value::as_str),
        Some("principal_token" | "internal_system")
    ) {
        "system"
    } else {
        "external"
    };
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,$4,$5,$6,'info',$7)"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(with_governance(payload, governance)))
    .bind(origin)
    .execute(&mut **tx)
    .await
    .map_err(task_db_err)?;
    Ok(())
}

async fn register_task_idempotency_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    scope: &str,
    payload: &Value,
) -> Result<(), ApiError> {
    let Some(key) = headers
        .get("Idempotency-Key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    let request_hash = format!(
        "{:x}",
        Sha256::digest(redact_value(payload).to_string().as_bytes())
    );
    let inserted = sqlx::query_scalar::<_, bool>(
        r#"INSERT INTO request_idempotency (company_id,scope,idempotency_key,request_hash)
           VALUES ($1,$2,$3,$4)
           ON CONFLICT (company_id,scope,idempotency_key) DO NOTHING
           RETURNING true"#,
    )
    .bind(company_id)
    .bind(scope)
    .bind(key)
    .bind(request_hash)
    .fetch_optional(&mut **tx)
    .await
    .map_err(task_db_err)?
    .unwrap_or(false);
    if !inserted {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"duplicate idempotency key","scope":scope})),
        ));
    }
    Ok(())
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks",
            get(list_tasks).post(create_task),
        )
        .route(
            "/api/company/companies/:company_id/recovery-executions",
            get(list_recovery_executions),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id",
            delete(delete_task),
        )
        .route("/api/company/tasks/:task_id/state", patch(patch_task_state))
        .route(
            "/api/company/tasks/:task_id/terminal-break-glass",
            post(post_task_terminal_break_glass),
        )
        .route(
            "/api/company/tasks/:task_id/blocker",
            patch(patch_task_blocker),
        )
        .route(
            "/api/company/companies/:company_id/spawn-rules",
            get(list_spawn_rules).post(create_spawn_rule),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/spawn-subagents",
            post(spawn_subagent_tasks),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/handoffs",
            get(list_task_handoffs).post(post_task_handoff),
        )
        .route(
            "/api/company/task-handoffs/:handoff_id/review",
            post(review_task_handoff),
        )
        .route(
            "/api/company/task-handoffs/:handoff_id/actions/token",
            post(issue_handoff_action_token),
        )
        .route(
            "/api/company/task-handoffs/actions/verify",
            post(verify_handoff_action_token),
        )
        .route(
            "/api/company/companies/:company_id/tasks/queue",
            get(list_task_queue),
        )
        .route(
            "/api/company/tasks/:task_id/context",
            patch(patch_task_context),
        )
        .route("/api/company/tasks/:task_id/sla", patch(patch_task_sla))
        .route(
            "/api/company/tasks/:task_id/decision",
            post(post_task_decision),
        )
        .route(
            "/api/company/tasks/:task_id/requires-human",
            post(post_task_requires_human),
        )
        .route("/api/company/tasks/:task_id/checkout", post(checkout_task))
        .route(
            "/api/company/tasks/:task_id/release",
            post(release_task_http),
        )
        .route(
            "/api/company/tasks/:task_id/stigmergic-note",
            post(post_task_stigmergic_note),
        )
        .route(
            "/api/company/tasks/:task_id/harness-overlay",
            post(post_task_harness_overlay),
        )
}

fn company_advisory_lock_key(company_id: Uuid) -> i64 {
    let b = company_id.as_bytes();
    i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

pub(crate) async fn next_task_display_number_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<i32, sqlx::Error> {
    let key = company_advisory_lock_key(company_id);
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(key)
        .execute(&mut **tx)
        .await?;
    sqlx::query_scalar::<_, i32>(
        "SELECT COALESCE(MAX(display_number), 0) + 1 FROM tasks WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

#[derive(sqlx::FromRow, Serialize)]
pub(crate) struct TaskRow {
    pub(crate) id: Uuid,
    pub(crate) company_id: Uuid,
    pub(crate) primary_goal_id: Option<Uuid>,
    pub(crate) project_id: Option<Uuid>,
    pub(crate) goal_ancestry: Value,
    pub(crate) title: String,
    pub(crate) specification: Option<String>,
    pub(crate) workspace_attachment_paths: Value,
    pub(crate) capability_refs: SqlxJson<Value>,
    pub(crate) state: String,
    pub(crate) owner_persona: Option<String>,
    pub(crate) parent_task_id: Option<Uuid>,
    pub(crate) spawned_by_rule_id: Option<Uuid>,
    pub(crate) checked_out_by: Option<String>,
    pub(crate) checked_out_until: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) priority: i32,
    pub(crate) display_number: i32,
    pub(crate) requires_human: bool,
    pub(crate) due_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) blocked_by_task_id: Option<Uuid>,
    pub(crate) created_at: String,
}

#[derive(sqlx::FromRow)]
pub(crate) struct TaskRunSnapRow {
    pub(crate) task_id: Uuid,
    pub(crate) run_id: Option<Uuid>,
    pub(crate) dispatch_generation: Option<Uuid>,
    pub(crate) run_status: String,
    pub(crate) tool_calls: i32,
    pub(crate) log_tail: String,
    pub(crate) finished_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) updated_at: chrono::DateTime<chrono::Utc>,
}

async fn upsert_run_snapshot_running(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO task_run_snapshots (task_id, company_id, run_status, tool_calls, log_tail, finished_at)
           VALUES ($1, $2, 'running', 0, '', NULL)
           ON CONFLICT (task_id) DO UPDATE SET
             run_status = 'running',
             tool_calls = 0,
             log_tail = '',
             finished_at = NULL,
             updated_at = NOW()"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// On checkout release: mark a still-`running` snapshot as success without clobbering `error` / `idle`.
async fn finalize_run_snapshot_on_release(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE task_run_snapshots
           SET run_status = CASE WHEN run_status = 'running' THEN 'success' ELSE run_status END,
               finished_at = CASE
                   WHEN run_status = 'running' AND finished_at IS NULL THEN NOW()
                   ELSE finished_at
               END,
               updated_at = NOW()
           WHERE task_id = $1
             AND run_id IS NULL
             AND dispatch_generation IS NULL"#,
    )
    .bind(task_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const MAX_STIGMERGIC_NOTES: usize = 100;

#[derive(Deserialize)]
struct PostStigmergicNoteBody {
    text: String,
    #[serde(default)]
    actor: String,
    #[serde(default)]
    meta: Option<Value>,
}

/// Append a short handoff note on the task (`context_notes`); merged into `llm-context` for the next assignee.
async fn post_task_stigmergic_note(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PostStigmergicNoteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let text = redact_secret_text(body.text.trim());
    if text.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "text required" })),
        ));
    }
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "operator").await?;

    let row =
        sqlx::query_as::<_, (SqlxJson<Value>,)>("SELECT context_notes FROM tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
    let Some((SqlxJson(notes_val_raw),)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };

    let mut arr = match notes_val_raw {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    let mut note_obj = serde_json::Map::new();
    note_obj.insert("at".into(), json!(chrono::Utc::now().to_rfc3339()));
    note_obj.insert("actor".into(), json!(actor));
    note_obj.insert("text".into(), json!(text.clone()));
    if let Some(m) = body.meta {
        note_obj.insert("meta".into(), redact_value(&m));
    }
    arr.push(Value::Object(note_obj));
    if arr.len() > MAX_STIGMERGIC_NOTES {
        let drop = arr.len() - MAX_STIGMERGIC_NOTES;
        arr = arr.split_off(drop);
    }
    let new_notes = redact_value(&Value::Array(arr));

    sqlx::query("UPDATE tasks SET context_notes = $2, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .bind(SqlxJson(new_notes.clone()))
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_stigmergic_note_added",
        "task",
        &task_id.to_string(),
        json!({"note":text}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;
    emit_task_event(
        pool,
        task_id,
        company_id,
        "stigmergic_note",
        &actor,
        json!({ "note": text }),
    )
    .await;

    Ok(Json(json!({ "ok": true, "context_notes": new_notes })))
}

fn note_is_harness_overlay(n: &Value) -> bool {
    if n.get("actor").and_then(|x| x.as_str()) == Some("harness_overlay") {
        return true;
    }
    n.get("meta")
        .and_then(|m| m.get("kind"))
        .and_then(|k| k.as_str())
        == Some("harness_overlay")
}

#[derive(Deserialize)]
struct ApplyHarnessOverlayBody {
    text: String,
    #[serde(default)]
    overlay_id: Option<String>,
    #[serde(default)]
    meta: Option<Value>,
}

#[derive(Deserialize)]
struct PostHarnessOverlayBody {
    #[serde(default)]
    apply: Option<ApplyHarnessOverlayBody>,
    #[serde(default)]
    clear: bool,
    /// When clearing, optionally remove only this overlay id (`meta.overlay_id` match).
    #[serde(default)]
    overlay_id: Option<String>,
}

fn overlay_proposal_digest(text: &str, meta: &Value) -> String {
    let mut normalized = meta.clone();
    if let Some(obj) = normalized.as_object_mut() {
        for key in [
            "promote",
            "verified_by",
            "reviewer",
            "approved_by",
            "proposal_digest",
        ] {
            obj.remove(key);
        }
    }
    let payload = serde_json::to_vec(&json!({"text":text,"meta":normalized}))
        .expect("overlay proposal payload is serializable");
    format!("sha256:{:x}", Sha256::digest(payload))
}

async fn recorded_overlay_proposal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    overlay_id: &str,
) -> Result<(String, Uuid, String), ApiError> {
    sqlx::query_as(
        r#"SELECT actor,
                  (payload#>>'{governance,identity,agent_id}')::uuid,
                  payload->>'proposal_digest'
           FROM governance_events
           WHERE company_id=$1 AND subject_type='task' AND subject_id=$2
             AND action='harness_overlay_proposed' AND origin='system'
             AND payload->>'overlay_id'=$3
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(overlay_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(task_db_err)?
    .filter(|(proposer, _, digest): &(String, Uuid, String)| {
        !proposer.trim().is_empty() && !digest.trim().is_empty()
    })
    .ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error":"authenticated_overlay_proposal_receipt_required",
                "message":"Apply the authenticated proposal before promoting it",
            })),
        )
    })
}

/// Task-local continual-harness overlay: append or clear reversible `context_notes`
/// surfaced under **Task-local harness overlay** in `llm-context`.
async fn post_task_harness_overlay(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PostHarnessOverlayBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "continual_harness").await?;
    let row = sqlx::query_as::<_, (SqlxJson<Value>, Uuid)>(
        "SELECT context_notes, company_id FROM tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some((SqlxJson(notes_val_raw), company_id)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };

    if body.clear && body.apply.is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "clear and apply are mutually exclusive" })),
        ));
    }

    let mut arr = match notes_val_raw {
        Value::Array(a) => a,
        _ => Vec::new(),
    };

    if body.clear {
        let filter_id = body
            .overlay_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        arr.retain(|n| {
            if !note_is_harness_overlay(n) {
                return true;
            }
            if let Some(want) = filter_id {
                let got = n
                    .get("meta")
                    .and_then(|m| m.get("overlay_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                got != want
            } else {
                false
            }
        });
    } else if let Some(ap) = body.apply {
        let text = redact_text(ap.text.trim());
        if text.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "apply.text required" })),
            ));
        }
        let mut meta = redact_value(&ap.meta.unwrap_or_else(|| json!({})));
        if !meta.is_object() {
            meta = json!({
                "artifact_kind": "harness_overlay",
                "schema_version": super::promotion_gates::ARTIFACT_SCHEMA_VERSION,
                "payload": meta,
            });
        } else if let Some(obj) = meta.as_object_mut() {
            obj.entry("artifact_kind".to_string())
                .or_insert_with(|| json!("harness_overlay"));
            obj.entry("schema_version".to_string())
                .or_insert_with(|| json!(super::promotion_gates::ARTIFACT_SCHEMA_VERSION));
            if let Some(oid) = ap
                .overlay_id
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                obj.entry("overlay_id".to_string())
                    .or_insert(Value::String(oid.to_string()));
            }
        }
        let promote = meta.get("promote").and_then(Value::as_bool) == Some(true);
        let authenticated =
            require_company_agent_principal_tx(&mut tx, company_id, &headers).await?;
        let recorded_proposer = if promote {
            let overlay_id = meta
                .get("overlay_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error":"promoted overlay requires overlay_id"})),
                    )
                })?;
            let (proposer, proposer_principal_id, proposal_digest) =
                recorded_overlay_proposal_tx(&mut tx, company_id, task_id, overlay_id).await?;
            if let Some(claimed) = meta
                .get("proposed_by")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                if !separate_verifier::actors_same(claimed, &proposer) {
                    return Err((
                        StatusCode::FORBIDDEN,
                        Json(json!({
                            "error":"promotion_proposer_does_not_match_recorded_proposal",
                            "claimed_proposer":claimed,
                            "recorded_proposer":proposer,
                        })),
                    ));
                }
            }
            meta.as_object_mut()
                .expect("overlay metadata normalized to object")
                .insert("proposed_by".to_string(), json!(&proposer));
            if overlay_proposal_digest(&text, &meta) != proposal_digest {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"promoted_overlay_payload_mismatch",
                        "message":"Promotion must match the exact recorded proposal payload",
                    })),
                ));
            }
            meta.as_object_mut()
                .expect("overlay metadata normalized to object")
                .insert("proposal_digest".to_string(), json!(proposal_digest));
            Some((proposer, proposer_principal_id))
        } else {
            let proposer = separate_verifier::require_claim_matches_authenticated_proposer(
                &authenticated,
                meta.get("proposed_by").and_then(Value::as_str),
                "harness_overlay_propose",
            )?
            .to_string();
            let obj = meta
                .as_object_mut()
                .expect("overlay metadata normalized to object");
            obj.insert("proposed_by".to_string(), json!(&proposer));
            for key in ["verified_by", "reviewer", "approved_by"] {
                obj.remove(key);
            }
            let proposal_digest = overlay_proposal_digest(&text, &meta);
            meta.as_object_mut()
                .expect("overlay metadata normalized to object")
                .insert("proposal_digest".to_string(), json!(proposal_digest));
            None
        };
        super::promotion_gates::validate_ship_artifact_meta(
            &mut meta,
            promote.then_some(&authenticated),
            recorded_proposer.as_ref().map(|(name, _)| name.as_str()),
            recorded_proposer
                .as_ref()
                .map(|(_, principal_id)| *principal_id),
        )?;
        let note = json!({
            "at": chrono::Utc::now().to_rfc3339(),
            "actor": "harness_overlay",
            "text": text,
            "meta": meta,
        });
        arr.push(note);
        if arr.len() > MAX_STIGMERGIC_NOTES {
            let drop = arr.len() - MAX_STIGMERGIC_NOTES;
            arr = arr.split_off(drop);
        }
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "set clear=true or provide apply object" })),
        ));
    }

    let new_notes = redact_value(&Value::Array(arr.clone()));

    sqlx::query("UPDATE tasks SET context_notes = $2, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .bind(SqlxJson(new_notes.clone()))
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let (action, receipt_payload) = if body.clear {
        (
            "harness_overlay_cleared",
            json!({"clear":true,"overlay_filter":body.overlay_id}),
        )
    } else {
        let meta = arr
            .last()
            .and_then(|note| note.get("meta"))
            .expect("applied overlay note has metadata");
        let promoted = meta.get("promote").and_then(Value::as_bool) == Some(true);
        (
            if promoted {
                "harness_overlay_promoted"
            } else {
                "harness_overlay_proposed"
            },
            json!({
                "clear":false,
                "overlay_id":meta.get("overlay_id"),
                "proposal_digest":meta.get("proposal_digest"),
                "proposed_by":meta.get("proposed_by"),
                "verified_by":meta.get("verified_by"),
                "promote":promoted,
            }),
        )
    };
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        action,
        "task",
        &task_id.to_string(),
        receipt_payload,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;

    emit_task_event(
        pool,
        task_id,
        company_id,
        action,
        &actor,
        json!({ "context_notes_len": arr.len() }),
    )
    .await;

    Ok(Json(json!({ "ok": true, "context_notes": new_notes })))
}

#[derive(Deserialize, Default)]
struct ListRecoveryExecutionsQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    proposal_task_id: Option<Uuid>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn list_recovery_executions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListRecoveryExecutionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let status = query
        .status
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());
    if status
        .as_deref()
        .is_some_and(|value| !matches!(value, "pending" | "executing" | "applied" | "failed"))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"unknown recovery execution status"})),
        ));
    }
    let limit = query.limit.unwrap_or(100);
    let offset = query.offset.unwrap_or(0);
    if !(1..=500).contains(&limit) || !(0..=100_000).contains(&offset) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"bounded recovery execution pagination required"})),
        ));
    }
    let rows: Vec<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
                 'id',outbox.id,
                 'company_id',outbox.company_id,
                 'proposal_task_id',outbox.proposal_task_id,
                 'failed_task_id',outbox.failed_task_id,
                 'action',outbox.action,
                 'approval_event_seq',outbox.approval_event_seq,
                 'status',outbox.status,
                 'attempt_count',outbox.attempt_count,
                 'next_attempt_at',outbox.next_attempt_at,
                 'lease_generation',outbox.lease_generation,
                 'lease_expires_at',outbox.lease_expires_at,
                 'last_error',outbox.last_error,
                 'created_at',outbox.created_at,
                 'updated_at',outbox.updated_at,
                 'applied_at',outbox.applied_at)
           FROM company_recovery_execution_outbox outbox
           WHERE outbox.company_id=$1
             AND ($2::text IS NULL OR outbox.status=$2)
             AND ($3::uuid IS NULL OR outbox.proposal_task_id=$3)
           ORDER BY outbox.created_at DESC,outbox.id DESC
           LIMIT $4 OFFSET $5"#,
    )
    .bind(company_id)
    .bind(status)
    .bind(query.proposal_task_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(task_db_err)?;
    let next_offset = (rows.len() == limit as usize).then_some(offset + limit);
    Ok(Json(redact_value(&json!({
        "company_id":company_id,
        "executions":rows,
        "limit":limit,
        "offset":offset,
        "next_offset":next_offset,
    }))))
}

#[derive(Deserialize, Default)]
struct ListTasksQuery {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

fn normalize_list_tasks_query(
    query: ListTasksQuery,
) -> Result<(Option<String>, Option<String>, i64, i64), ApiError> {
    let state = query
        .state
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if state.as_deref().is_some_and(|state| {
        !matches!(
            state,
            "open"
                | "in_progress"
                | "blocked"
                | "waiting_admin"
                | "close_pending"
                | "done"
                | "closed"
                | "cancelled"
        )
    }) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"unknown task state filter","state":state})),
        ));
    }
    let agent = query
        .agent
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if agent
        .as_ref()
        .is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"agent filter exceeds identity bounds"})),
        ));
    }
    let limit = query.limit.unwrap_or(500);
    if !(1..=500).contains(&limit) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"limit must be between 1 and 500"})),
        ));
    }
    let offset = query.offset.unwrap_or(0);
    if !(0..=100_000).contains(&offset) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"offset must be between 0 and 100000"})),
        ));
    }
    Ok((state, agent, limit, offset))
}

async fn list_tasks(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListTasksQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let (state, agent, limit, offset) = normalize_list_tasks_query(query)?;
    let rows = sqlx::query_as::<_, TaskRow>(
        r#"SELECT id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                  owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text
           FROM tasks
           WHERE company_id = $1
             AND ($2::text IS NULL OR state = $2)
             AND ($3::text IS NULL OR checked_out_by = $3 OR owner_persona = $3)
           ORDER BY priority DESC, created_at, id
           LIMIT $4 OFFSET $5"#,
    )
    .bind(company_id)
    .bind(state)
    .bind(agent)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let task_ids = rows.iter().map(|task| task.id).collect::<Vec<_>>();
    let snaps = sqlx::query_as::<_, TaskRunSnapRow>(
        r#"SELECT snapshot.task_id, snapshot.run_id, snapshot.dispatch_generation,
                  snapshot.run_status, snapshot.tool_calls,
                  snapshot.log_tail, snapshot.finished_at, snapshot.updated_at
           FROM task_run_snapshots snapshot
           JOIN tasks task
             ON task.company_id=snapshot.company_id
            AND task.id=snapshot.task_id
           WHERE snapshot.company_id = $1
             AND snapshot.task_id=ANY($2)
             AND (
                 task.state NOT IN ('done','closed')
                 OR snapshot.run_id=task.terminal_run_id
             )"#,
    )
    .bind(company_id)
    .bind(&task_ids)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let smap: std::collections::HashMap<Uuid, TaskRunSnapRow> =
        snaps.into_iter().map(|s| (s.task_id, s)).collect();
    let tasks: Vec<Value> = rows
        .into_iter()
        .filter_map(|t| {
            let mut v = serde_json::to_value(&t).ok()?;
            if let Value::Object(ref mut obj) = v {
                let run_val = if let Some(s) = smap.get(&t.id) {
                    json!({
                        "status": s.run_status,
                        "tool_calls": s.tool_calls,
                        "log_tail": if s.run_status == "settlement_pending" {
                            ""
                        } else {
                            s.log_tail.as_str()
                        },
                        "finished_at": s.finished_at.map(|d| d.to_rfc3339()),
                        "updated_at": s.updated_at.to_rfc3339(),
                    })
                } else {
                    Value::Null
                };
                obj.insert("run".to_string(), run_val);
            }
            Some(v)
        })
        .collect();
    let next_offset = (tasks.len() == limit as usize).then_some(offset + limit);
    Ok(Json(redact_value(&json!({
        "tasks":tasks,
        "limit":limit,
        "offset":offset,
        "next_offset":next_offset,
    }))))
}

#[derive(Deserialize)]
/// # What is a Task?
///
/// A task is the **atomic unit of organizational intent** in Company OS.  It is not merely a
/// to-do item — it is a *stigmergic coordination artifact* that carries everything an agent
/// (or human) needs to pick up work without re-discovering context.
///
/// ## Purpose & utility
///
/// | Dimension            | What the task provides                                               |
/// |----------------------|----------------------------------------------------------------------|
/// | **Commitment**       | An explicit promise that outcome X will be reached by persona Y      |
/// | **Context capsule**  | `specification`, `workspace_attachment_paths`, `capability_refs` and |
/// |                      | `context_notes` form a self-contained brief any agent can cold-start |
/// | **Stigmergic trail** | `context_notes` accumulates operator messages, agent replies, and    |
/// |                      | run telemetry so every handoff is lossless — no institutional memory |
/// |                      | escapes into chat logs that disappear                                |
/// | **Governance gate**  | `requires_human` stops the flow for explicit human approval;         |
/// |                      | the decision log (`governance_events`) is immutable                  |
/// | **Work queue slot**  | `priority`, `checked_out_by`, `checked_out_until` implement a        |
/// |                      | distributed, lease-based work queue agents poll for their next turn  |
/// | **Learning trigger** | When a task completes, its `context_notes` digest becomes a          |
/// |                      | candidate for company shared memory (`company_memory_entries`)       |
///
/// ## Lifecycle
/// ```text
/// open → in_progress (checkout) → [waiting_admin | blocked] → done / cancelled
///                                      ↑ requires_human gate
/// ```
///
/// ## Design rule
/// Keep tasks *narrow but rich*: one clear outcome, fully specified context.  A task that needs
/// five sub-tasks spawned is healthy.  A task with a vague title and no specification is not.
struct CreateTaskBody {
    title: String,
    #[serde(default)]
    specification: Option<String>,
    /// Paths relative to company `hsmii_home` workspace (Paperclip-style pointers).
    #[serde(default)]
    workspace_attachment_paths: Option<Vec<String>>,
    /// Links to skills, SOPs, tools, packs, or agent templates: strings or `{ "kind", "ref" }`.
    #[serde(default)]
    capability_refs: Option<Vec<Value>>,
    /// Normalized flat-intake hints. All channels collapse to one TaskEnvelope before bead routing.
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    source_ref: Option<String>,
    #[serde(default)]
    intent: Option<String>,
    #[serde(default)]
    project_hint: Option<String>,
    #[serde(default)]
    customer_hint: Option<String>,
    #[serde(default)]
    evidence_refs: Option<Vec<String>>,
    #[serde(default)]
    dedupe_keys: Option<Vec<String>>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    primary_goal_id: Option<Uuid>,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    owner_persona: Option<String>,
    /// Identity claim for governance attribution. When a principal token is
    /// presented this must equal the authenticated principal (or "operator").
    /// Distinct from `owner_persona`, which only *assigns* the task and may name
    /// any persona.
    #[serde(default)]
    actor: Option<String>,
    /// Pre-assign to a specific agent persona slug. Validated against company_agents roster.
    #[serde(default)]
    checked_out_by: Option<String>,
    #[serde(default)]
    parent_task_id: Option<Uuid>,
    /// Execution provenance injected by Company OS tools. Direct human/API
    /// task creation may omit it; a rule-spawned subagent may not use the
    /// generic create-task path to delegate around the depth fence.
    #[serde(default)]
    execution_task_id: Option<Uuid>,
    #[serde(default)]
    spawned_by_rule_id: Option<Uuid>,
    /// Declared dependency: this task cannot start until the referenced task completes.
    #[serde(default)]
    blocked_by_task_id: Option<Uuid>,
    /// Optional deadline (ISO 8601). Surfaced in dashboard overdue alerts and SLA tracking.
    #[serde(default)]
    due_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Task queue ordering (higher runs first in `ORDER BY priority DESC`). Omitted or reviewer-deferred uses 0.
    #[serde(default)]
    priority: Option<i32>,
}

pub(crate) fn workspace_attachment_paths_json(paths: Option<Vec<String>>) -> Value {
    let arr: Vec<Value> = paths
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| Value::String(redact_text(&s)))
        .collect();
    Value::Array(arr)
}

const MAX_CAPABILITY_REFS: usize = 32;
const MAX_CAPABILITY_REF_LEN: usize = 256;

/// Normalize task capability links: strings become `{ kind: skill, ref }`; objects require `ref` and optional `kind`.
pub(crate) fn normalize_capability_refs(raw: Option<Vec<Value>>) -> Result<Value, String> {
    let Some(items) = raw else {
        return Ok(json!([]));
    };
    if items.len() > MAX_CAPABILITY_REFS {
        return Err(format!(
            "capability_refs: at most {MAX_CAPABILITY_REFS} entries"
        ));
    }
    let mut out: Vec<Value> = Vec::new();
    for (i, v) in items.into_iter().enumerate() {
        let obj = match v {
            Value::String(s) => {
                let r = s.trim();
                if r.is_empty() {
                    return Err(format!("capability_refs[{i}]: empty string"));
                }
                if r.len() > MAX_CAPABILITY_REF_LEN {
                    return Err(format!("capability_refs[{i}]: ref too long"));
                }
                json!({ "kind": "skill", "ref": r })
            }
            Value::Object(map) => {
                let ref_v = map
                    .get("ref")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let Some(r) = ref_v else {
                    return Err(format!("capability_refs[{i}]: missing ref"));
                };
                if r.len() > MAX_CAPABILITY_REF_LEN {
                    return Err(format!("capability_refs[{i}]: ref too long"));
                }
                let kind = map
                    .get("kind")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("skill")
                    .to_ascii_lowercase();
                if !matches!(
                    kind.as_str(),
                    "skill" | "sop" | "tool" | "pack" | "agent" | "ticket" | "mode" | "label"
                ) {
                    return Err(format!(
                        "capability_refs[{i}]: kind must be skill|sop|tool|pack|agent|ticket|mode|label"
                    ));
                }
                let role = map
                    .get("role")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(rv) = role {
                    if rv.len() > 32 {
                        return Err(format!("capability_refs[{i}]: role too long"));
                    }
                    json!({ "kind": kind, "ref": r, "role": rv })
                } else {
                    json!({ "kind": kind, "ref": r })
                }
            }
            _ => return Err(format!("capability_refs[{i}]: expected string or object")),
        };
        out.push(obj);
    }
    Ok(Value::Array(out))
}

async fn create_task(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CreateTaskBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let title = redact_text(body.title.trim());
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }
    let mut ancestry_json = json!([]);
    if let Some(gid) = body.primary_goal_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM goals WHERE id = $1 AND company_id = $2)",
        )
        .bind(gid)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
        if !ok {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "primary_goal_id not in company" })),
            ));
        }
        let chain = compute_goal_ancestry(pool, company_id, gid)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
        ancestry_json = serde_json::to_value(&chain).unwrap_or(json!([]));
    }

    let mut project_uuid: Option<Uuid> = None;
    if let Some(pid) = body.project_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1 AND company_id = $2)",
        )
        .bind(pid)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
        if !ok {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "project_id not in company" })),
            ));
        }
        project_uuid = Some(pid);
    }

    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    // Identity claim is a dedicated field, decoupled from `owner_persona` (a
    // task assignment, not an identity assertion). This lets an authenticated
    // principal create a task owned by a different persona.
    let claimed_actor = body.actor.as_deref().unwrap_or("");
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, claimed_actor, "operator").await?;
    // "a task assignment, not an identity assertion" is exactly why this check belongs
    // here: being allowed to create a task says nothing about who may be put on it.
    enforce_assignment_within_subtree_tx(
        &mut tx,
        company_id,
        &actor,
        body.owner_persona.as_deref(),
        "owner_persona",
    )
    .await?;
    if let Some(execution_task_id) = body.execution_task_id {
        let spawned_by_rule_id: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT spawned_by_rule_id FROM tasks WHERE id=$1 AND company_id=$2 FOR SHARE",
        )
        .bind(execution_task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(task_db_err)?;
        let Some(spawned_by_rule_id) = spawned_by_rule_id else {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"execution_task_id not in company"})),
            ));
        };
        if spawned_by_rule_id.is_some() {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"subagents cannot create or spawn delegated tasks",
                    "code":"nested_subagent_spawn_forbidden"
                })),
            ));
        }
    }
    register_task_idempotency_tx(
        &mut tx,
        company_id,
        &headers,
        "task_create",
        &json!({"title":title,"primary_goal_id":body.primary_goal_id,"project_id":body.project_id,"parent_task_id":body.parent_task_id}),
    )
    .await?;
    for (field, reference) in [
        ("parent_task_id", body.parent_task_id),
        ("blocked_by_task_id", body.blocked_by_task_id),
    ] {
        if let Some(reference) = reference {
            let valid: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=$1 AND company_id=$2)",
            )
            .bind(reference)
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":e.to_string()})),
                )
            })?;
            if !valid {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":format!("{field} not in company")})),
                ));
            }
        }
    }
    if let Some(rule_id) = body.spawned_by_rule_id {
        let valid: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM task_spawn_rules WHERE id=$1 AND company_id=$2)",
        )
        .bind(rule_id)
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":e.to_string()})),
            )
        })?;
        if !valid {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"spawned_by_rule_id not in company"})),
            ));
        }
    }
    let display_n = next_task_display_number_tx(&mut tx, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let ws_json = workspace_attachment_paths_json(body.workspace_attachment_paths.clone());
    let flat_intake = flat_intake_artifacts(
        TaskEnvelopeInput {
            source: body.source.as_deref().map(redact_text),
            source_ref: body.source_ref.as_deref().map(redact_text),
            intent: body
                .intent
                .as_deref()
                .map(redact_text)
                .or_else(|| Some(title.clone())),
            priority: body.priority,
            project_hint: body
                .project_hint
                .as_deref()
                .map(redact_text)
                .or_else(|| project_uuid.map(|id| id.to_string())),
            customer_hint: body.customer_hint.as_deref().map(redact_text),
            evidence_refs: body
                .evidence_refs
                .clone()
                .unwrap_or_else(|| body.workspace_attachment_paths.clone().unwrap_or_default())
                .into_iter()
                .map(|v| redact_text(&v))
                .collect(),
            dedupe_keys: body
                .dedupe_keys
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|v| redact_text(&v))
                .collect(),
            tags: body
                .tags
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|v| redact_text(&v))
                .collect(),
        },
        &[],
    );
    let redacted_capability_refs = body.capability_refs.clone().map(|items| {
        items
            .into_iter()
            .map(|item| redact_value(&item))
            .collect::<Vec<_>>()
    });
    let flat_refs = append_flat_bead_capability_refs(redacted_capability_refs, &flat_intake);
    let caps_json = normalize_capability_refs(Some(flat_refs))
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let priority_val = body.priority.unwrap_or(0).clamp(-1000, 1000);

    // Validate checked_out_by against the agent roster
    let checked_out_by_val = if let Some(ref slug) = body.checked_out_by {
        let slug = redact_text(slug.trim());
        if !slug.is_empty() {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active')",
            )
            .bind(company_id)
            .bind(&slug)
            .fetch_one(&mut *tx)
            .await
            .unwrap_or(false);
            if !exists {
                // Warn but don't block — the agent may be added later
                tracing::warn!(
                    target: "hsm_company_tasks",
                    company_id = %company_id,
                    checked_out_by = %slug,
                    "creating task assigned to unrecognized agent persona"
                );
            }
            Some(slug)
        } else {
            None
        }
    } else {
        None
    };

    let row = sqlx::query_as::<_, TaskRow>(
        r#"INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title,
                              specification, workspace_attachment_paths, capability_refs,
                              owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
                              blocked_by_task_id, due_at, display_number, priority)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(company_id)
    .bind(body.primary_goal_id)
    .bind(project_uuid)
    .bind(SqlxJson(ancestry_json))
    .bind(&title)
    .bind(body.specification.as_deref().map(redact_text))
    .bind(SqlxJson(ws_json))
    .bind(SqlxJson(caps_json))
    .bind(body.owner_persona.as_deref().map(redact_text))
    .bind(&checked_out_by_val)
    .bind(body.parent_task_id)
    .bind(body.spawned_by_rule_id)
    .bind(body.blocked_by_task_id)
    .bind(body.due_at)
    .bind(display_n)
    .bind(priority_val)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    // Part of the same transaction as the task insert: if the receipt fails we
    // must roll the task back too, not silently ship a 201 for a task that the
    // aborted transaction will discard at commit.
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_created",
        "task",
        &row.id.to_string(),
        json!({
            "title": &row.title,
            "owner_persona": &row.owner_persona,
            "primary_goal_id": row.primary_goal_id,
            "parent_task_id": row.parent_task_id,
            "display_number": row.display_number,
            "capability_refs": &row.capability_refs.0,
            "flat_intake": flat_intake.clone(),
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

    emit_task_event(
        pool,
        row.id,
        company_id,
        "created",
        &actor,
        json!({ "title": row.title, "owner_persona": row.owner_persona }),
    )
    .await;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "task": row, "flat_intake": flat_intake })),
    ))
}

#[derive(Deserialize, Default)]
struct PatchTaskSlaBody {
    #[serde(default)]
    due_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    sla_policy: Option<String>,
    #[serde(default)]
    escalate_after: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    status_reason: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
}

#[derive(sqlx::FromRow, Serialize)]
struct TaskSlaRow {
    id: Uuid,
    company_id: Uuid,
    due_at: Option<chrono::DateTime<chrono::Utc>>,
    sla_policy: Option<String>,
    escalate_after: Option<chrono::DateTime<chrono::Utc>>,
    status_reason: Option<String>,
    priority: i32,
    updated_at: String,
}

async fn patch_task_sla(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PatchTaskSlaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let sla_policy = body.sla_policy.as_deref().map(redact_text);
    let status_reason = body.status_reason.as_deref().map(redact_text);
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    let row = sqlx::query_as::<_, TaskSlaRow>(
        r#"UPDATE tasks SET
            due_at = COALESCE($2, due_at),
            sla_policy = COALESCE($3, sla_policy),
            escalate_after = COALESCE($4, escalate_after),
            status_reason = COALESCE($5, status_reason),
            priority = COALESCE($6, priority),
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, due_at, sla_policy, escalate_after, status_reason, priority, updated_at::text"#,
    )
    .bind(task_id)
    .bind(body.due_at)
    .bind(sla_policy.as_ref())
    .bind(body.escalate_after)
    .bind(status_reason.as_ref())
    .bind(body.priority)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let Some(task) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    task_mutation_receipt_tx(&mut tx, company_id, &actor, "task_sla_updated", "task", &task_id.to_string(), json!({"due_at":body.due_at,"sla_policy":sla_policy,"escalate_after":body.escalate_after,"status_reason":status_reason,"priority":body.priority}), &governance).await?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(redact_value(&json!({ "task": task }))))
}

#[derive(Deserialize, Default)]
struct PatchTaskContextBody {
    #[serde(default)]
    specification: Option<String>,
    #[serde(default)]
    workspace_attachment_paths: Option<Vec<String>>,
    #[serde(default)]
    capability_refs: Option<Vec<Value>>,
    #[serde(default)]
    actor: Option<String>,
}

async fn patch_task_context(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PatchTaskContextBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.specification.is_none()
        && body.workspace_attachment_paths.is_none()
        && body.capability_refs.is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "specification, workspace_attachment_paths, or capability_refs required" }),
            ),
        ));
    }
    let ws_bind: Option<SqlxJson<Value>> = body
        .workspace_attachment_paths
        .as_ref()
        .map(|p| SqlxJson(workspace_attachment_paths_json(Some(p.clone()))));
    let caps_bind: Option<SqlxJson<Value>> = if let Some(ref c) = body.capability_refs {
        let redacted = c.iter().map(redact_value).collect::<Vec<_>>();
        Some(SqlxJson(
            normalize_capability_refs(Some(redacted))
                .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?,
        ))
    } else {
        None
    };
    let company_id = sqlx::query_scalar::<_, Uuid>("SELECT company_id FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":e.to_string()})),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"task not found"})),
            )
        })?;
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let claimed = body.actor.as_deref().unwrap_or("operator");
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, claimed, "operator").await?;
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            specification = COALESCE($2, specification),
            workspace_attachment_paths = COALESCE($3, workspace_attachment_paths),
            capability_refs = COALESCE($4, capability_refs),
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(body.specification.as_deref().map(redact_text))
    .bind(ws_bind)
    .bind(caps_bind)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(task) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    task_mutation_receipt_tx(
        &mut tx,
        task.company_id,
        &actor,
        "task_context_updated",
        "task",
        &task_id.to_string(),
        json!({
            "specification":&task.specification,
            "workspace_attachment_paths":&task.workspace_attachment_paths,
            "capability_refs":&task.capability_refs.0,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    Ok(Json(redact_value(&json!({ "task": task }))))
}

#[derive(Deserialize, Default)]
struct TaskQueueQuery {
    #[serde(default)]
    view: Option<String>,
}

#[derive(sqlx::FromRow, Serialize)]
struct QueueTaskRow {
    id: Uuid,
    company_id: Uuid,
    title: String,
    state: String,
    priority: i32,
    due_at: Option<chrono::DateTime<chrono::Utc>>,
    escalate_after: Option<chrono::DateTime<chrono::Utc>>,
    checked_out_by: Option<String>,
    decision_mode: String,
    created_at: String,
    requires_human: bool,
}

async fn list_task_queue(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<TaskQueueQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let view = q
        .view
        .as_deref()
        .unwrap_or("all")
        .trim()
        .to_ascii_lowercase();

    let sql = match view.as_str() {
        "overdue" => {
            r#"SELECT id, company_id, title, state, priority, due_at, escalate_after, checked_out_by,
                      CASE
                        WHEN state = 'blocked' THEN 'blocked'
                        WHEN state = 'waiting_admin' THEN 'admin_required'
                        WHEN requires_human THEN 'admin_required'
                        ELSE 'auto'
                      END AS decision_mode,
                      created_at::text,
                      requires_human
               FROM tasks
               WHERE company_id = $1
                 AND due_at IS NOT NULL
                 AND due_at < NOW()
                 AND state NOT IN ('done','closed','cancelled')
               ORDER BY priority DESC, due_at ASC, created_at"#
        }
        "atrisk" => {
            r#"SELECT id, company_id, title, state, priority, due_at, escalate_after, checked_out_by,
                      CASE
                        WHEN state = 'blocked' THEN 'blocked'
                        WHEN state = 'waiting_admin' THEN 'admin_required'
                        WHEN requires_human THEN 'admin_required'
                        ELSE 'auto'
                      END AS decision_mode,
                      created_at::text,
                      requires_human
               FROM tasks
               WHERE company_id = $1
                 AND escalate_after IS NOT NULL
                 AND escalate_after <= NOW() + INTERVAL '2 hours'
                 AND state NOT IN ('done','closed','cancelled')
               ORDER BY escalate_after ASC, priority DESC, created_at"#
        }
        "waiting_admin" | "pending_approvals" => {
            r#"SELECT id, company_id, title, state, priority, due_at, escalate_after, checked_out_by,
                      'admin_required' AS decision_mode,
                      created_at::text,
                      requires_human
               FROM tasks
               WHERE company_id = $1
                 AND state = 'waiting_admin'
               ORDER BY priority DESC, created_at"#
        }
        "blocked" => {
            r#"SELECT id, company_id, title, state, priority, due_at, escalate_after, checked_out_by,
                      'blocked' AS decision_mode,
                      created_at::text,
                      requires_human
               FROM tasks
               WHERE company_id = $1
                 AND state = 'blocked'
               ORDER BY priority DESC, created_at"#
        }
        "human_inbox" => {
            r#"SELECT id, company_id, title, state, priority, due_at, escalate_after, checked_out_by,
                      CASE
                        WHEN state = 'blocked' THEN 'blocked'
                        WHEN state = 'waiting_admin' THEN 'admin_required'
                        WHEN requires_human THEN 'admin_required'
                        ELSE 'auto'
                      END AS decision_mode,
                      created_at::text,
                      requires_human
               FROM tasks
               WHERE company_id = $1
                 AND state NOT IN ('done','closed','cancelled')
                 AND (requires_human OR state IN ('waiting_admin','blocked'))
               ORDER BY priority DESC, created_at"#
        }
        _ => {
            r#"SELECT id, company_id, title, state, priority, due_at, escalate_after, checked_out_by,
                      CASE
                        WHEN state = 'blocked' THEN 'blocked'
                        WHEN state = 'waiting_admin' THEN 'admin_required'
                        WHEN requires_human THEN 'admin_required'
                        ELSE 'auto'
                      END AS decision_mode,
                      created_at::text,
                      requires_human
               FROM tasks
               WHERE company_id = $1
               ORDER BY priority DESC, created_at"#
        }
    };

    let rows = sqlx::query_as::<_, QueueTaskRow>(sql)
        .bind(company_id)
        .fetch_all(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    Ok(Json(json!({
        "view": view,
        "tasks": rows,
    })))
}

#[derive(Deserialize)]
struct PostTaskDecisionBody {
    decision_mode: String,
    #[serde(default)]
    actor: String,
    #[serde(default)]
    reason: String,
}

async fn post_task_decision(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(task_id): Path<Uuid>,
    Json(body): Json<PostTaskDecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(decision) = normalize_decision(&body.decision_mode) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "decision_mode must be auto|admin_required|blocked" })),
        ));
    };
    let reason = redact_text(body.reason.trim());
    let status_reason = if reason.is_empty() {
        format!("policy:{decision}")
    } else {
        format!("policy:{decision}:{reason}")
    };

    let company_id = sqlx::query_scalar::<_, Uuid>("SELECT company_id FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":e.to_string()})),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"task not found"})),
            )
        })?;
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "admin").await?;
    require_human_task_authority_tx(&mut tx, company_id, &actor, &governance).await?;
    let task_identity: (Option<Uuid>, SqlxJson<Value>) = sqlx::query_as(
        "SELECT parent_task_id,capability_refs FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    let recovery_parent = task_identity.0.filter(|_| {
        task_identity.1 .0.as_array().is_some_and(|refs| {
            refs.iter().any(|reference| {
                reference.get("kind").and_then(Value::as_str) == Some("replanner")
                    && reference.get("ref").and_then(Value::as_str)
                        == Some(super::replanner::PROPOSAL_MARKER)
            })
        })
    });
    let recovery_action = if recovery_parent.is_some() && decision == "auto" {
        Some(
            super::replanner::RecoveryAction::from_status_reason(Some(&status_reason)).ok_or_else(
                || {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "error":"approved recovery reason must select retry, re-decompose, or cancel downstream"
                        })),
                    )
                },
            )?,
        )
    } else {
        None
    };
    // Approved recovery proposals are owned by the durable replanner outbox,
    // never released as ordinary `open` work that generic auto-dispatch may claim.
    let next_state = if recovery_action.is_some() {
        "in_progress"
    } else {
        match decision {
            "blocked" => "blocked",
            "admin_required" => "waiting_admin",
            _ => "open",
        }
    };
    if let Some(k) = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let payload = json!({
            "task_id": task_id,
            "decision_mode": decision,
            "reason": &reason,
        });
        let mut hasher = Sha256::new();
        hasher.update(payload.to_string().as_bytes());
        let request_hash = format!("{:x}", hasher.finalize());
        let ok = sqlx::query_scalar::<_, bool>(
            r#"INSERT INTO request_idempotency (company_id,scope,idempotency_key,request_hash)
               VALUES ($1,'task_decision',$2,$3)
               ON CONFLICT (company_id,scope,idempotency_key) DO NOTHING
               RETURNING true"#,
        )
        .bind(company_id)
        .bind(k)
        .bind(request_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":e.to_string()})),
            )
        })?
        .is_some();
        if !ok {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"duplicate idempotency key"})),
            ));
        }
    }

    if decision == "auto" && recovery_parent.is_none() {
        if !super::task_admission::lock_task_admission_scope_tx(&mut tx, company_id, task_id)
            .await
            .map_err(task_db_err)?
        {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "task not found" })),
            ));
        }
        sqlx::query("SAVEPOINT task_decision_auto_release")
            .execute(&mut *tx)
            .await
            .map_err(task_db_err)?;
    }
    let task = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            state = $2,
            status_reason = $3,
            requires_human = CASE WHEN $2 IN ('open','in_progress') THEN FALSE ELSE requires_human END,
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(next_state)
    .bind(status_reason.clone())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(task) = task else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    // `auto` releases a human decision back to the queue; it does not start
    // work. Only the checkout boundary can move an admitted task in progress.
    // Re-use the locked readiness predicate after the controlled update so an
    // unfinished predecessor/running execution rolls back the release.
    if decision == "auto" && recovery_parent.is_none() {
        let admission =
            super::task_admission::check_task_readiness_tx(&mut tx, company_id, task_id, &actor)
                .await
                .map_err(task_db_err)?;
        if let Err(refusal) = admission {
            // Keep the rejection receipt but discard the speculative release:
            // a failed readiness check must not leave a task looking runnable.
            sqlx::query("ROLLBACK TO SAVEPOINT task_decision_auto_release")
                .execute(&mut *tx)
                .await
                .map_err(task_db_err)?;
            sqlx::query("RELEASE SAVEPOINT task_decision_auto_release")
                .execute(&mut *tx)
                .await
                .map_err(task_db_err)?;
            task_mutation_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                "task_admission_refused",
                "task",
                &task_id.to_string(),
                json!({
                    "schema":"company_os.task_admission_refusal.v1",
                    "requested_agent":actor,
                    "reason":refusal.code(),
                    "entry_point":"human_decision_release",
                }),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(task_db_err)?;
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"task admission refused","reason":refusal.code()})),
            ));
        }
        sqlx::query("RELEASE SAVEPOINT task_decision_auto_release")
            .execute(&mut *tx)
            .await
            .map_err(task_db_err)?;
    }
    if let Some(failed_task_id) = recovery_parent {
        let event_type = match decision {
            "auto" => "recovery_proposal_approved",
            "blocked" => "recovery_proposal_refused",
            _ => "recovery_proposal_human_required",
        };
        let recovery = super::replanner::RecoveryAction::from_status_reason(Some(&status_reason))
            .map(super::replanner::RecoveryAction::slug);
        super::replanner::append_recovery_event_once_tx(
            &mut tx,
            company_id,
            task_id,
            failed_task_id,
            event_type,
            &actor,
            json!({"decision_mode":decision,"recovery":recovery}),
        )
        .await
        .map_err(task_db_err)?;
        if let Some(action) = recovery_action {
            super::replanner::enqueue_approved_recovery_tx(
                &mut tx,
                company_id,
                task_id,
                failed_task_id,
                action,
            )
            .await
            .map_err(task_db_err)?;
        }
    }
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_policy_decision",
        "task",
        &task_id.to_string(),
        json!({"decision_mode":decision,"reason":reason}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;

    Ok(Json(json!({
        "task": task,
        "decision_mode": decision,
    })))
}

#[derive(Deserialize)]
struct PostRequiresHumanBody {
    requires_human: bool,
    #[serde(default)]
    actor: String,
    #[serde(default)]
    reason: String,
}

/// Agents (or operators) set `requires_human` so the item appears in the Paperclip-style human inbox.
async fn post_task_requires_human(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PostRequiresHumanBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let (company_id, pre_actor) = {
        let mut pre_tx = pool.begin().await.map_err(task_db_err)?;
        let company_id = task_company_id_tx(&mut pre_tx, task_id).await?;
        let (actor, _) =
            task_mutation_guard_tx(&mut pre_tx, company_id, &headers, &body.actor, "agent").await?;
        pre_tx.commit().await.map_err(task_db_err)?;
        (company_id, actor)
    };
    let mut reason = redact_text(body.reason.trim());
    let mut requires_human = body.requires_human;
    let reputation_query = format!(
        "task_requires_human:{} actor:{} reason:{}",
        task_id, pre_actor, reason
    );
    let reputation_score = query_reputation(&reputation_query).await;
    if reputation_score.low_reputation {
        requires_human = true;
        let rep_reason = format!(
            "reputation_low:{}",
            reputation_score
                .score
                .map(|s| format!("{s:.2}"))
                .unwrap_or_else(|| "unknown".to_string())
        );
        if reason.is_empty() {
            reason = rep_reason;
        } else if !reason.contains("reputation_low") {
            reason.push_str(" | ");
            reason.push_str(&rep_reason);
        }
    }
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let current_company_id = task_company_id_tx(&mut tx, task_id).await?;
    if current_company_id != company_id {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"task company changed during authorization"})),
        ));
    }
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "agent").await?;
    if !requires_human {
        require_human_task_authority_tx(&mut tx, company_id, &actor, &governance).await?;
    }
    register_task_idempotency_tx(
        &mut tx,
        company_id,
        &headers,
        "task_requires_human",
        &json!({"task_id":task_id,"requires_human":body.requires_human,"reason":reason}),
    )
    .await?;
    let task = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            requires_human = $2,
            status_reason = CASE
              WHEN $3 = '' THEN status_reason
              ELSE COALESCE(status_reason, '') || ' | human_queue:' || $3
            END,
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(requires_human)
    .bind(reason.as_str())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(task) = task else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    task_mutation_receipt_tx(&mut tx, company_id, &actor, "task_requires_human", "task", &task_id.to_string(), json!({"requires_human":requires_human,"reason":reason.clone(),"reputation_score":reputation_score.clone()}), &governance).await?;
    tx.commit().await.map_err(task_db_err)?;
    record_reputation_event(
        Some(pool),
        Some(task.company_id),
        Some(task.id),
        None,
        Some(&actor),
        "approval",
        &task.id.to_string(),
        if requires_human { "approval" } else { "query" },
        Some(&reputation_score),
        json!({
            "surface": "company_task_requires_human",
            "requested_requires_human": body.requires_human,
            "effective_requires_human": requires_human,
            "reason": reason.clone(),
        }),
    )
    .await;
    // Emit task event
    emit_task_event(
        pool,
        task_id,
        task.company_id,
        "requires_human",
        &actor,
        json!({
            "requires_human": requires_human,
            "reason": reason.clone(),
            "reputation_score": reputation_score.clone(),
        }),
    )
    .await;

    // Fire webhook if company has one configured — non-blocking
    if requires_human {
        if let Ok(Some(wh_url)) = sqlx::query_scalar::<_, Option<String>>(
            "SELECT webhook_url FROM companies WHERE id = $1",
        )
        .bind(task.company_id)
        .fetch_one(pool)
        .await
        {
            if !wh_url.is_empty() {
                let Ok(wh_url) = validate_outbound_url(&wh_url) else {
                    tracing::warn!(
                        target: "hsm_company_tasks",
                        company_id = %task.company_id,
                        task_id = %task_id,
                        "blocked task_requires_human webhook URL by outbound policy"
                    );
                    return Ok(Json(json!({ "task": task })));
                };
                let wh_payload = json!({
                    "event": "task_requires_human",
                    "task_id": task_id,
                    "company_id": task.company_id,
                    "title": task.title,
                    "reason": reason.clone(),
                    "actor": actor,
                    "reputation_score": reputation_score.clone(),
                });
                tokio::spawn(async move {
                    let client = reqwest::Client::builder()
                        .redirect(reqwest::redirect::Policy::none())
                        .timeout(std::time::Duration::from_secs(10))
                        .build()
                        .unwrap_or_default();
                    let _ = client.post(wh_url).json(&wh_payload).send().await;
                });
            }
        }
    }

    Ok(Json(
        json!({ "task": task, "reputation_score": reputation_score }),
    ))
}

#[derive(Deserialize)]
struct CheckoutBody {
    agent_ref: String,
    #[serde(default = "default_ttl")]
    ttl_sec: i64,
}

fn default_ttl() -> i64 {
    3600
}

async fn checkout_task(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CheckoutBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let agent = redact_text(body.agent_ref.trim());
    if agent.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "agent_ref required" })),
        ));
    }
    let company_id: Option<Uuid> = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id = $1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let Some(company_id) = company_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    // Authenticate before resolving the budget identity. The budget lookup is
    // deliberately outside the authority-lock transaction because it uses the
    // pool; holding the lock while acquiring another connection can deadlock a
    // bounded pool. The final mutation transaction revalidates the same
    // principal and delegation after the budget check.
    {
        let mut auth_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .map_err(|error| task_db_err(sqlx::Error::Protocol(error.to_string())))?;
        task_mutation_guard_tx(&mut auth_tx, company_id, &headers, &agent, "agent").await?;
        auth_tx.commit().await.map_err(task_db_err)?;
    }
    enforce_runtime_budget_stop(pool, company_id, &agent).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| task_db_err(sqlx::Error::Protocol(error.to_string())))?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &agent, "agent").await?;
    let admission =
        super::task_admission::check_checkout_admission_tx(&mut tx, company_id, task_id, &agent)
            .await
            .map_err(task_db_err)?;
    let admission_kind = match admission {
        Ok(kind) => kind,
        Err(refusal) => {
            let reason = refusal.code();
            task_mutation_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                "task_admission_refused",
                "task",
                &task_id.to_string(),
                json!({
                    "schema": "company_os.task_admission_refusal.v1",
                    "requested_agent": agent,
                    "reason": reason,
                    "entry_point": "manual_checkout",
                }),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(task_db_err)?;
            let status = if refusal == super::task_admission::TaskAdmissionRefusal::NotFound {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::CONFLICT
            };
            return Err((
                status,
                Json(json!({
                    "error": "task admission refused",
                    "reason": reason,
                })),
            ));
        }
    };
    let ttl_sec = body.ttl_sec.clamp(60, 86_400);
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            checked_out_by = $1,
            checked_out_until = NOW() + ($2::bigint * INTERVAL '1 second'),
            state = CASE WHEN state = 'open' THEN 'in_progress' ELSE state END,
            updated_at = NOW()
           WHERE id = $3 AND company_id = $4
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(&agent)
    .bind(ttl_sec)
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(t) = row else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "checkout failed — task not found or already checked out"
            })),
        ));
    };

    let agent_run_profile = agents::resolve_run_profile_for_task(
        pool,
        t.company_id,
        &agent,
        t.owner_persona.as_deref(),
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    tracing::info!(
        target: "hsm_company_agent_inject",
        task_id = %task_id,
        company_id = %t.company_id,
        endpoint = "task_checkout",
        checkout_ref = %agent,
        company_agent_row_found = agent_run_profile.resolved,
        addon_bytes = agent_run_profile.system_context_addon_bytes,
        matched_as = ?agent_run_profile.matched_as,
        agent_id = ?agent_run_profile.agent_id,
        adapter_type = ?agent_run_profile.adapter_type,
        adapter_profile_non_null = agent_run_profile.resolved,
    );

    let gov_payload = json!({
        "checkout_ref": agent,
        "resolved": agent_run_profile.resolved,
        "agent_id": agent_run_profile.agent_id,
        "matched_as": agent_run_profile.matched_as,
        "matched_agent_name": agent_run_profile.matched_agent_name,
        "adapter_type": agent_run_profile.adapter_type,
        "system_context_addon_bytes": agent_run_profile.system_context_addon_bytes,
        "admission_kind": admission_kind.as_str(),
    });
    upsert_run_snapshot_running(&mut tx, t.company_id, task_id)
        .await
        .map_err(task_db_err)?;
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_checkout_agent_profile",
        "task",
        &task_id.to_string(),
        gov_payload,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;

    Ok(Json(json!({
        "task": t,
        "agent_run_profile": agent_run_profile,
    })))
}

#[derive(Deserialize)]
pub(crate) struct ReleaseBody {
    #[serde(default)]
    pub(crate) actor: String,
}

/// `DELETE /api/company/companies/:company_id/tasks/:task_id`
async fn delete_task(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    let deleted: bool = sqlx::query_scalar("SELECT company_runtime_delete_unsettled_task($1,$2)")
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    if !deleted {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_deleted",
        "task",
        &task_id.to_string(),
        json!({"deleted":true}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(json!({ "deleted": true })))
}

#[derive(serde::Deserialize, Default)]
struct PatchTaskStateBody {
    state: String,
    #[serde(default)]
    actor: String,
    #[serde(default)]
    expected_state: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    source_revision: Option<String>,
}

#[derive(serde::Deserialize, Default)]
struct PatchTaskBlockerBody {
    #[serde(default)]
    blocked_by_task_id: Option<Uuid>,
    #[serde(default)]
    actor: String,
}

/// `PATCH /api/company/tasks/:task_id/state`
async fn patch_task_state(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PatchTaskStateBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let allowed = [
        "done",
        "closed",
        "cancelled",
        "open",
        "in_progress",
        "blocked",
        "waiting_admin",
    ];
    let state = body.state.trim().to_lowercase();
    if !allowed.contains(&state.as_str()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("state must be one of: {}", allowed.join(", ")) })),
        ));
    }
    if state == "in_progress" {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"direct in_progress transition is forbidden; use the canonical checkout endpoint"}),
            ),
        ));
    }
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "operator").await?;
    require_human_task_authority_tx(&mut tx, company_id, &actor, &governance).await?;
    let current_state: String =
        sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(task_db_err)?;
    if let Some(expected_state) = body
        .expected_state
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if current_state != expected_state {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"task state changed after the caller snapshot",
                    "code":"task_state_snapshot_stale",
                    "expected_state":expected_state,
                    "current_state":current_state,
                })),
            ));
        }
    }
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(redact_text);
    let source_revision = body
        .source_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if reason.as_ref().is_some_and(|value| value.len() > 1024)
        || source_revision.is_some_and(|value| value.len() > 512)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"state transition evidence exceeds bounds"})),
        ));
    }
    if current_state == "close_pending" && !matches!(state.as_str(), "done" | "closed") {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "close_pending may only leave through canonical terminal settlement",
                "code": "task_close_pending_settlement_required",
            })),
        ));
    }
    let mut state_changed = true;
    if matches!(state.as_str(), "done" | "closed") {
        let target = if state == "done" {
            super::task_terminal_settlement::TerminalTaskState::Done
        } else {
            super::task_terminal_settlement::TerminalTaskState::Closed
        };
        let settlement = super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx, company_id, task_id, target, None,
        )
        .await
        .map_err(task_db_err)?;
        if let Err(refusal) = settlement {
            if refusal
                == super::task_terminal_settlement::TerminalSettlementRefusal::AlreadyTerminal
            {
                let current: String =
                    sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
                        .bind(company_id)
                        .bind(task_id)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(task_db_err)?;
                if current == state {
                    state_changed = false;
                } else {
                    return Err((
                        StatusCode::CONFLICT,
                        Json(json!({
                            "error": "task terminal transition refused",
                            "code": refusal.code(),
                            "current_state": current,
                        })),
                    ));
                }
            } else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "task terminal transition refused",
                        "code": refusal.code(),
                    })),
                ));
            }
        }
    } else {
        sqlx::query("UPDATE tasks SET state=$2, updated_at=NOW() WHERE id=$1")
            .bind(task_id)
            .bind(&state)
            .execute(&mut *tx)
            .await
            .map_err(task_db_err)?;
    }
    let row = sqlx::query_as::<_, TaskRow>(
        r#"SELECT id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification,
                  workspace_attachment_paths, capability_refs, state, owner_persona, parent_task_id,
                  spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number,
                  requires_human, due_at, blocked_by_task_id, created_at::text
           FROM tasks WHERE id=$1"#,
    )
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(task_db_err)?;
    let Some(t) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    if state_changed {
        task_mutation_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "task_state_changed",
            "task",
            &task_id.to_string(),
            json!({
                "from":current_state,
                "to":state,
                "reason":reason.clone(),
                "source_revision":source_revision,
            }),
            &governance,
        )
        .await?;
        super::execution_log::append_tx(
            &mut tx,
            task_id,
            t.company_id,
            "state_change",
            &actor,
            json!({
                "from":current_state,
                "to":state,
                "reason":reason,
                "source_revision":source_revision,
            }),
        )
        .await
        .map_err(task_db_err)?;
    }
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(json!({ "task": t, "idempotent": !state_changed })))
}

/// `PATCH /api/company/tasks/:task_id/blocker` — set or clear `blocked_by_task_id`.
async fn patch_task_blocker(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PatchTaskBlockerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    // Acquire the company graph lock before any task-row lock. Concurrent
    // opposite-edge requests begin from different rows, so taking row locks
    // first can deadlock while each waits on the other's graph traversal.
    let company_id = task_company_id_unlocked_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "operator").await?;
    // The cycle check and edge update must be one company-wide serializable
    // decision. Per-task row locks alone cannot protect concurrent A->B/B->A
    // updates because they begin from different task rows.
    let key = company_advisory_lock_key(company_id);
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(key)
        .execute(&mut *tx)
        .await
        .map_err(task_db_err)?;
    if let Some(blocker_id) = body.blocked_by_task_id {
        if blocker_id == task_id {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"task cannot block itself"})),
            ));
        }
        let valid: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE id=$1 AND company_id=$2)")
                .bind(blocker_id)
                .bind(company_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":e.to_string()})),
                    )
                })?;
        if !valid {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"blocked_by_task_id not in company"})),
            ));
        }
        let creates_cycle: bool = sqlx::query_scalar(
            r#"WITH RECURSIVE blockers(id, blocked_by_task_id) AS (
                 SELECT id, blocked_by_task_id FROM tasks WHERE id=$1 AND company_id=$2
                 UNION ALL
                 SELECT t.id, t.blocked_by_task_id FROM tasks t
                 JOIN blockers b ON t.id=b.blocked_by_task_id
                 WHERE t.company_id=$2
               )
               SELECT EXISTS(SELECT 1 FROM blockers WHERE id=$3)"#,
        )
        .bind(blocker_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":e.to_string()})),
            )
        })?;
        if creates_cycle {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"blocker would create a dependency cycle"})),
            ));
        }
    }
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET blocked_by_task_id = $2, updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification,
                     workspace_attachment_paths, capability_refs, state, owner_persona, parent_task_id,
                     spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number,
                     requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(body.blocked_by_task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(t) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_blocker_updated",
        "task",
        &task_id.to_string(),
        json!({"blocked_by_task_id":body.blocked_by_task_id}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;
    emit_task_event(
        pool,
        task_id,
        t.company_id,
        "blocker_update",
        &actor,
        json!({ "blocked_by_task_id": body.blocked_by_task_id }),
    )
    .await;
    Ok(Json(json!({ "task": t })))
}

async fn release_task_http(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ReleaseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    release_task_impl(st, task_id, Some(headers), body).await
}

#[cfg(test)]
pub(crate) async fn release_task(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<ReleaseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    release_task_impl(st, task_id, None, body).await
}

pub(crate) async fn record_dispatch_checkout_release_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    via: &str,
) -> Result<(), sqlx::Error> {
    let governance = governance_context_tx(
        tx,
        company_id,
        actor,
        TASK_MUTATION_SCOPE,
        Some(&json!({ "auth_mode": "internal_system" })),
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,'release_checkout','task',$3,$4,'info','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(with_governance(
        json!({
            "via": via,
            "run_id": run_id,
            "dispatch_generation": dispatch_generation,
        }),
        &governance,
    )))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn release_task_impl(
    st: ConsoleState,
    task_id: Uuid,
    headers: Option<HeaderMap>,
    body: ReleaseBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) = if let Some(headers) = headers.as_ref() {
        task_mutation_guard_tx(&mut tx, company_id, headers, &body.actor, "console").await?
    } else {
        let actor = if body.actor.trim().is_empty() {
            "console".to_string()
        } else {
            redact_text(body.actor.trim())
        };
        let governance = governance_context_tx(
            &mut tx,
            company_id,
            &actor,
            TASK_MUTATION_SCOPE,
            Some(&json!({"auth_mode":"internal_system"})),
        )
        .await
        .map_err(task_db_err)?;
        (actor, governance)
    };
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            checked_out_by = NULL,
            checked_out_until = NULL,
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(t) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    finalize_run_snapshot_on_release(&mut tx, task_id)
        .await
        .map_err(task_db_err)?;
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "release_checkout",
        "task",
        &task_id.to_string(),
        json!({"via":"release_task"}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;

    Ok(Json(json!({ "task": t })))
}

#[derive(sqlx::FromRow, Serialize)]
struct SpawnRuleRow {
    id: Uuid,
    company_id: Uuid,
    trigger_state: String,
    title_pattern: Option<String>,
    owner_persona: Option<String>,
    max_subtasks: i32,
    subagent_persona: String,
    handoff_contract: SqlxJson<Value>,
    review_contract: SqlxJson<Value>,
    active: bool,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct CreateSpawnRuleBody {
    #[serde(default = "default_trigger_state_open")]
    trigger_state: String,
    #[serde(default)]
    title_pattern: Option<String>,
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default = "default_max_subtasks")]
    max_subtasks: i32,
    subagent_persona: String,
    #[serde(default)]
    handoff_contract: Value,
    #[serde(default)]
    review_contract: Value,
}

fn default_trigger_state_open() -> String {
    "open".to_string()
}

fn default_max_subtasks() -> i32 {
    3
}

async fn list_spawn_rules(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, SpawnRuleRow>(
        r#"SELECT id, company_id, trigger_state, title_pattern, owner_persona, max_subtasks, subagent_persona,
                  handoff_contract, review_contract, active, created_at::text, updated_at::text
           FROM task_spawn_rules
           WHERE company_id = $1
           ORDER BY active DESC, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(redact_value(&json!({ "rules": rows }))))
}

async fn create_spawn_rule(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CreateSpawnRuleBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let persona = redact_text(body.subagent_persona.trim());
    if persona.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "subagent_persona required" })),
        ));
    }
    if body.max_subtasks < 1 || body.max_subtasks > 20 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "max_subtasks must be 1..20" })),
        ));
    }
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    // A spawn rule is an assignment with a delay on it: every task it spawns lands on
    // `subagent_persona`. Checking only at spawn time would let an upward rule sit in
    // the table looking legitimate until it fired, so the rule itself is bounded here.
    // The owner is the authority the rule acts on behalf of when it names a subagent,
    // falling back to the creating principal when the rule leaves the owner open.
    let rule_authority = body
        .owner_persona
        .as_deref()
        .map(str::trim)
        .filter(|owner| !owner.is_empty())
        .unwrap_or(actor.as_str());
    enforce_assignment_within_subtree_tx(
        &mut tx,
        company_id,
        rule_authority,
        Some(persona.as_str()),
        "subagent_persona",
    )
    .await?;
    let row = sqlx::query_as::<_, SpawnRuleRow>(
        r#"INSERT INTO task_spawn_rules
           (company_id, trigger_state, title_pattern, owner_persona, max_subtasks, subagent_persona, handoff_contract, review_contract, active)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,true)
           RETURNING id, company_id, trigger_state, title_pattern, owner_persona, max_subtasks, subagent_persona,
                     handoff_contract, review_contract, active, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.trigger_state.trim().to_ascii_lowercase())
    .bind(body.title_pattern.as_deref().map(redact_text))
    .bind(body.owner_persona.as_deref().map(redact_text))
    .bind(body.max_subtasks)
    .bind(&persona)
    .bind(SqlxJson(redact_value(&body.handoff_contract)))
    .bind(SqlxJson(redact_value(&body.review_contract)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    task_mutation_receipt_tx(&mut tx, company_id, &actor, "task_spawn_rule_created", "task_spawn_rule", &row.id.to_string(), json!({"trigger_state":&row.trigger_state,"max_subtasks":row.max_subtasks,"subagent_persona":&row.subagent_persona}), &governance).await?;
    tx.commit().await.map_err(task_db_err)?;
    Ok((
        StatusCode::CREATED,
        Json(redact_value(&json!({ "rule": row }))),
    ))
}

#[derive(Deserialize)]
struct SpawnSubagentsBody {
    #[serde(default)]
    actor: String,
}

async fn spawn_subagent_tasks(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<SpawnSubagentsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut kbytes = [0u8; 8];
    kbytes.copy_from_slice(&task_id.as_bytes()[..8]);
    let lock_key = i64::from_be_bytes(kbytes);
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "spawn_engine").await?;
    let parent = sqlx::query_as::<_, TaskRow>(
        r#"SELECT id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona,
                  parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text
           FROM tasks WHERE id = $1 AND company_id = $2 FOR SHARE"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(task_db_err)?;
    let Some(parent) = parent else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    if parent.spawned_by_rule_id.is_some() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"subagents cannot spawn subagents",
                "code":"nested_subagent_spawn_forbidden"
            })),
        ));
    }
    let got_lock: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(lock_key)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
    if !got_lock {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"task spawn already in progress"})),
        ));
    }
    if let Some(k) = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let request_hash = format!(
            "{:x}",
            Sha256::digest(json!({"task_id":task_id}).to_string().as_bytes())
        );
        let ok = sqlx::query_scalar::<_, bool>(
            r#"INSERT INTO request_idempotency (company_id,scope,idempotency_key,request_hash)
               VALUES ($1,'spawn_subagents',$2,$3)
               ON CONFLICT (company_id,scope,idempotency_key) DO NOTHING
               RETURNING true"#,
        )
        .bind(company_id)
        .bind(k)
        .bind(request_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(task_db_err)?
        .unwrap_or(false);
        if !ok {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"duplicate idempotency key"})),
            ));
        }
    }

    let rules = sqlx::query_as::<_, SpawnRuleRow>(
        r#"SELECT id, company_id, trigger_state, title_pattern, owner_persona, max_subtasks, subagent_persona,
                  handoff_contract, review_contract, active, created_at::text, updated_at::text
           FROM task_spawn_rules WHERE company_id = $1 AND active = true ORDER BY created_at"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;

    let mut created: Vec<TaskRow> = Vec::new();
    for r in rules {
        if r.trigger_state != parent.state.to_ascii_lowercase() {
            continue;
        }
        if let Some(tp) = &r.title_pattern {
            if !parent
                .title
                .to_ascii_lowercase()
                .contains(&tp.to_ascii_lowercase())
            {
                continue;
            }
        }
        if let Some(owner) = &r.owner_persona {
            if !parent
                .owner_persona
                .as_deref()
                .unwrap_or("")
                .eq_ignore_ascii_case(owner)
            {
                continue;
            }
        }
        for i in 0..r.max_subtasks {
            let display_n = next_task_display_number_tx(&mut tx, company_id)
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": e.to_string()})),
                    )
                })?;
            let title = format!("{} · {} #{:02}", parent.title, r.subagent_persona, i + 1);
            let row = sqlx::query_as::<_, TaskRow>(
                r#"INSERT INTO tasks
                   (company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona, parent_task_id, spawned_by_rule_id, priority, display_number)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'open',$9,$10,$11,$12,$13)
                   RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona,
                             parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
            )
            .bind(company_id)
            .bind(parent.primary_goal_id)
            .bind(parent.project_id)
            .bind(SqlxJson(parent.goal_ancestry.clone()))
            .bind(title)
            .bind(parent.specification.clone())
            .bind(SqlxJson(parent.workspace_attachment_paths.clone()))
            .bind(SqlxJson(parent.capability_refs.0.clone()))
            .bind(r.subagent_persona.clone())
            .bind(task_id)
            .bind(r.id)
            .bind(parent.priority)
            .bind(display_n)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
            created.push(row);
        }
    }
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_spawn_subagents",
        "task",
        &task_id.to_string(),
        json!({
            "spawned_count": created.len(),
            "spawned_task_ids": created.iter().map(|task| task.id).collect::<Vec<_>>(),
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;

    Ok(Json(json!({ "spawned": created, "count": created.len() })))
}

#[derive(sqlx::FromRow, Serialize)]
struct TaskHandoffRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Uuid,
    from_agent: String,
    to_agent: String,
    handoff_contract: SqlxJson<Value>,
    review_contract: SqlxJson<Value>,
    status: String,
    notes: Option<String>,
    created_at: String,
    reviewed_at: Option<chrono::DateTime<chrono::Utc>>,
    reviewed_by: Option<String>,
}

#[derive(Deserialize)]
struct PostTaskHandoffBody {
    from_agent: String,
    to_agent: String,
    #[serde(default)]
    handoff_contract: Value,
    #[serde(default)]
    review_contract: Value,
    #[serde(default)]
    notes: String,
}

async fn list_task_handoffs(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, TaskHandoffRow>(
        r#"SELECT id, company_id, task_id, from_agent, to_agent, handoff_contract, review_contract, status, notes,
                  created_at::text, reviewed_at, reviewed_by
           FROM task_handoffs
           WHERE company_id = $1 AND task_id = $2
           ORDER BY created_at DESC"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_all(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok(Json(redact_value(&json!({ "handoffs": rows }))))
}

async fn post_task_handoff(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<PostTaskHandoffBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.from_agent.trim().is_empty() || body.to_agent.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "from_agent and to_agent required"})),
        ));
    }
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    register_task_idempotency_tx(
        &mut tx,
        company_id,
        &headers,
        "task_handoff_create",
        &json!({"task_id":task_id,"from_agent":body.from_agent,"to_agent":body.to_agent,"handoff_contract":body.handoff_contract,"review_contract":body.review_contract,"notes":body.notes}),
    )
    .await?;
    if governance.get("auth_mode").and_then(Value::as_str) == Some("principal_token")
        && actor != body.from_agent.trim()
    {
        let privileged: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND role IN ('owner','admin'))",
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(task_db_err)?;
        if !privileged {
            return Err((
                StatusCode::FORBIDDEN,
                Json(
                    json!({"error":"only the handoff sender or an authenticated owner/admin may create a handoff"}),
                ),
            ));
        }
    }
    // A handoff hands work *to* someone, so it is an assignment and gets the same
    // bound. Checked against `from_agent` rather than the acting principal: the block
    // above already established that the actor is either the sender or an owner/admin
    // acting for it, and it is the sender's position in the chart that decides how far
    // the work can travel.
    enforce_assignment_within_subtree_tx(
        &mut tx,
        company_id,
        body.from_agent.trim(),
        Some(body.to_agent.as_str()),
        "to_agent",
    )
    .await?;
    let task_in_company: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE id=$1 AND company_id=$2)")
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":e.to_string()})),
                )
            })?;
    if !task_in_company {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"task not in company"})),
        ));
    }
    let from_agent = redact_text(body.from_agent.trim());
    let to_agent = redact_text(body.to_agent.trim());
    let handoff_contract = redact_value(&body.handoff_contract);
    let review_contract = redact_value(&body.review_contract);
    let notes = redact_text(body.notes.trim());
    let row = sqlx::query_as::<_, TaskHandoffRow>(
        r#"INSERT INTO task_handoffs
           (company_id, task_id, from_agent, to_agent, handoff_contract, review_contract, status, notes)
           VALUES ($1,$2,$3,$4,$5,$6,'pending_review',$7)
           RETURNING id, company_id, task_id, from_agent, to_agent, handoff_contract, review_contract, status, notes,
                     created_at::text, reviewed_at, reviewed_by"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(&from_agent)
    .bind(&to_agent)
    .bind(SqlxJson(handoff_contract.clone()))
    .bind(SqlxJson(review_contract.clone()))
    .bind(&notes)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    task_mutation_receipt_tx(&mut tx, company_id, &actor, "task_handoff_created", "task_handoff", &row.id.to_string(), json!({"task_id":task_id,"from_agent":from_agent,"to_agent":to_agent,"handoff_contract":handoff_contract,"review_contract":review_contract,"notes":notes}), &governance).await?;
    tx.commit().await.map_err(task_db_err)?;
    Ok((
        StatusCode::CREATED,
        Json(redact_value(&json!({ "handoff": row }))),
    ))
}

#[derive(Deserialize)]
struct ReviewTaskHandoffBody {
    decision: String,
    reviewer: String,
    #[serde(default)]
    notes: String,
}

#[derive(Deserialize, Serialize)]
struct HandoffActionTokenPayload {
    handoff_id: Uuid,
    company_id: Uuid,
    reviewer: String,
    exp: i64,
    nonce: String,
}

#[derive(Deserialize)]
struct IssueHandoffActionTokenBody {
    reviewer: String,
    #[serde(default)]
    expires_minutes: Option<i64>,
}

#[derive(Deserialize)]
struct VerifyHandoffActionTokenBody {
    payload: HandoffActionTokenPayload,
    decision: String,
    signature: String,
    #[serde(default)]
    notes: String,
}

fn approval_action_secret() -> Option<String> {
    std::env::var("HSM_APPROVAL_ACTION_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn sign_handoff_action(
    secret: &str,
    payload: &HandoffActionTokenPayload,
    decision: &str,
) -> Result<String, String> {
    let payload_json =
        serde_json::to_string(payload).map_err(|e| format!("serialize payload: {e}"))?;
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    hasher.update(b"|");
    hasher.update(payload_json.as_bytes());
    hasher.update(b"|");
    hasher.update(decision.as_bytes());
    Ok(format!("{:x}", hasher.finalize()))
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut v = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        v |= x ^ y;
    }
    v == 0
}

async fn audit_security_action_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, $4, $5, $6, 'high', 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn apply_handoff_review(
    tx: &mut Transaction<'_, Postgres>,
    handoff_id: Uuid,
    expected_company_id: Option<Uuid>,
    decision: &str,
    reviewer: &str,
    notes: &str,
) -> Result<TaskHandoffRow, (StatusCode, Json<Value>)> {
    let next = match decision {
        "accept" | "accepted" => "accepted",
        "reject" | "rejected" => "rejected",
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"decision must be accept|reject"})),
            ));
        }
    };

    #[derive(sqlx::FromRow)]
    struct HandoffActors {
        from_agent: String,
    }
    let actors = sqlx::query_as::<_, HandoffActors>(
        r#"SELECT from_agent FROM task_handoffs
           WHERE id = $1 AND ($2::uuid IS NULL OR company_id = $2)"#,
    )
    .bind(handoff_id)
    .bind(expected_company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let Some(actors) = actors else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"handoff not found"})),
        ));
    };
    separate_verifier::require_distinct_verifier(reviewer, &actors.from_agent, "task_handoff")?;

    let row = sqlx::query_as::<_, TaskHandoffRow>(
        r#"UPDATE task_handoffs
           SET status = $2, reviewed_at = NOW(), reviewed_by = $3, notes = COALESCE(NULLIF($4,''), notes)
           WHERE id = $1
             AND status = 'pending_review'
             AND ($5::uuid IS NULL OR company_id = $5)
           RETURNING id, company_id, task_id, from_agent, to_agent, handoff_contract, review_contract, status, notes,
                     created_at::text, reviewed_at, reviewed_by"#,
    )
    .bind(handoff_id)
    .bind(next)
    .bind(reviewer.trim())
    .bind(redact_text(notes.trim()))
    .bind(expected_company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(h) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"handoff not found"})),
        ));
    };
    Ok(h)
}

async fn issue_handoff_action_token(
    State(st): State<ConsoleState>,
    Path(handoff_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<IssueHandoffActionTokenBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.reviewer.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"reviewer is required"})),
        ));
    }
    let secret = approval_action_secret().ok_or_else(|| {
        (
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({"error":"HSM_APPROVAL_ACTION_SECRET is not configured"})),
        )
    })?;
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let exists: Option<(Uuid, Uuid, String)> =
        sqlx::query_as("SELECT id, company_id, to_agent FROM task_handoffs WHERE id = $1 AND status='pending_review' FOR UPDATE")
            .bind(handoff_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?;
    let Some((_hid, company_id, to_agent)) = exists else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"handoff not found"})),
        ));
    };
    let (reviewer, governance) = task_mutation_guard_tx(
        &mut tx,
        company_id,
        &headers,
        body.reviewer.trim(),
        "operator",
    )
    .await?;
    if governance.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(
                json!({"error":"authenticated principal token required to issue a handoff action"}),
            ),
        ));
    }
    if reviewer != to_agent {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"only the authenticated handoff recipient may review"})),
        ));
    }
    let mins = body.expires_minutes.unwrap_or(30).clamp(1, 240);
    let payload = HandoffActionTokenPayload {
        handoff_id,
        company_id,
        reviewer,
        exp: (Utc::now() + chrono::Duration::minutes(mins)).timestamp(),
        nonce: Uuid::new_v4().to_string(),
    };
    let accept_signature = sign_handoff_action(&secret, &payload, "accept")
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;
    let reject_signature = sign_handoff_action(&secret, &payload, "reject")
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;

    audit_security_action_tx(
        &mut tx,
        company_id,
        &payload.reviewer,
        "handoff_action_token_issued",
        "task_handoff",
        &handoff_id.to_string(),
        with_governance(
            json!({"nonce":&payload.nonce,"expires_at":payload.exp}),
            &governance,
        ),
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;

    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    Ok(Json(json!({
        "payload": payload,
        "actions": [
            { "decision": "accept", "signature": accept_signature },
            { "decision": "reject", "signature": reject_signature }
        ],
        "expires_minutes": mins
    })))
}

async fn verify_handoff_action_token(
    State(st): State<ConsoleState>,
    Json(body): Json<VerifyHandoffActionTokenBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if Utc::now().timestamp() > body.payload.exp {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"action token expired"})),
        ));
    }
    let decision = body.decision.trim().to_ascii_lowercase();
    if decision != "accept" && decision != "reject" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"decision must be accept|reject"})),
        ));
    }
    let secret = approval_action_secret().ok_or_else(|| {
        (
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({"error":"HSM_APPROVAL_ACTION_SECRET is not configured"})),
        )
    })?;
    let expected = sign_handoff_action(&secret, &body.payload, &decision)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;
    if !constant_time_eq(body.signature.trim(), &expected) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid action signature"})),
        ));
    }
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let capability_auth = json!({
        "auth_mode":"handoff_action_token",
        "capability_nonce":body.payload.nonce,
    });
    let governance = governance_context_tx(
        &mut tx,
        body.payload.company_id,
        &body.payload.reviewer,
        TASK_MUTATION_SCOPE,
        Some(&capability_auth),
    )
    .await
    .map_err(task_db_err)?;
    let unscoped = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    if delegation_enforced_tx(&mut tx, body.payload.company_id)
        .await
        .map_err(task_db_err)?
        && unscoped
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"delegation required","scope":TASK_MUTATION_SCOPE})),
        ));
    }
    let claimed: Option<bool> = sqlx::query_scalar(
        r#"INSERT INTO handoff_action_nonces (nonce, handoff_id, company_id, used_at)
           VALUES ($1, $2, $3, NOW())
           ON CONFLICT (nonce) DO NOTHING
           RETURNING true"#,
    )
    .bind(body.payload.nonce.trim())
    .bind(body.payload.handoff_id)
    .bind(body.payload.company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    if claimed.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"approval action already used"})),
        ));
    }
    let row = apply_handoff_review(
        &mut tx,
        body.payload.handoff_id,
        Some(body.payload.company_id),
        &decision,
        &body.payload.reviewer,
        &body.notes,
    )
    .await?;
    audit_security_action_tx(
        &mut tx,
        row.company_id,
        &body.payload.reviewer,
        "handoff_review_verified",
        "task_handoff",
        &row.id.to_string(),
        with_governance(
            json!({
                "decision": decision,
                "verified": true,
                "task_id": row.task_id,
            }),
            &governance,
        ),
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    Ok(Json(redact_value(
        &json!({ "handoff": row, "verified": true }),
    )))
}

async fn review_task_handoff(
    State(st): State<ConsoleState>,
    Path(handoff_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ReviewTaskHandoffBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let authority: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT company_id, to_agent FROM task_handoffs WHERE id=$1 AND status='pending_review' FOR UPDATE",
    )
    .bind(handoff_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":e.to_string()}))))?;
    let Some((company_id, to_agent)) = authority else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"handoff not found or not pending review"})),
        ));
    };
    let (reviewer, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.reviewer, "operator").await?;
    if governance.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"authenticated principal token required to review a handoff"})),
        ));
    }
    if reviewer != to_agent {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"only the authenticated handoff recipient may review"})),
        ));
    }
    let decision = body.decision.trim().to_ascii_lowercase();
    let h = apply_handoff_review(
        &mut tx,
        handoff_id,
        Some(company_id),
        &decision,
        &reviewer,
        &body.notes,
    )
    .await?;
    audit_security_action_tx(
        &mut tx,
        h.company_id,
        &reviewer,
        "handoff_review",
        "task_handoff",
        &h.id.to_string(),
        with_governance(
            redact_value(&json!({
                "decision": decision,
                "verified": false,
                "task_id": h.task_id,
            })),
            &governance,
        ),
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    Ok(Json(redact_value(&json!({ "handoff": h }))))
}

#[cfg(test)]
mod governance_adoption_tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Method, Request};
    use chrono::DateTime;
    use tower::ServiceExt;

    mod close_pending_state_regression_tests;

    async fn test_company_and_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'test task', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id)
    }

    async fn seed_active_test_agent(pool: &PgPool, company_id: Uuid, name: &str) {
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active')",
        )
        .bind(company_id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn list_tasks_honors_state_agent_and_limit_query_filters(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('task-list-filters', 'task-list-filters') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for (title, task_state, owner, checkout, priority, display_number) in [
            ("done-owner", "done", Some("worker-a"), None, 9, 1),
            ("done-checkout", "done", None, Some("worker-a"), 8, 2),
            ("done-other", "done", Some("worker-b"), None, 10, 3),
            ("open-owner", "open", Some("worker-a"), None, 20, 4),
        ] {
            sqlx::query(
                r#"INSERT INTO tasks
                   (company_id,title,state,owner_persona,checked_out_by,priority,display_number)
                   VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
            )
            .bind(company_id)
            .bind(title)
            .bind(task_state)
            .bind(owner)
            .bind(checkout)
            .bind(priority)
            .bind(display_number)
            .execute(&pool)
            .await
            .unwrap();
        }
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-list-filters"),
            Some(pool),
        );
        let list = |query: &'static str| {
            let state = state.clone();
            async move {
                let response = router()
                    .with_state(state)
                    .oneshot(
                        Request::builder()
                            .uri(format!("/api/company/companies/{company_id}/tasks?{query}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let status = response.status();
                let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                (status, body)
            }
        };

        let (status, body) = list("state=done&agent=worker-a&limit=10").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["title"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["done-owner", "done-checkout"]
        );

        let (_, body) = list("state=done&agent=worker-a&limit=1").await;
        assert_eq!(
            body["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["title"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["done-owner"]
        );

        let (_, body) = list("state=done&agent=worker-a&limit=1&offset=1").await;
        assert_eq!(
            body["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["title"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["done-checkout"]
        );

        let (_, body) = list("state=open&agent=worker-a&limit=10").await;
        assert_eq!(
            body["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["title"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["open-owner"]
        );

        let (_, body) = list("state=done&agent=worker-b&limit=10").await;
        assert_eq!(
            body["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["title"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["done-other"]
        );

        let (status, body) = list("state=not-a-task-state").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "unknown task state filter");

        for query in ["limit=0", "limit=501", "offset=-1", "offset=100001"] {
            let (status, _) = list(query).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "query={query}");
        }
        assert_eq!(
            normalize_list_tasks_query(ListTasksQuery {
                agent: Some("x".repeat(257)),
                ..Default::default()
            })
            .unwrap_err()
            .0,
            StatusCode::BAD_REQUEST
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn checkout_release_never_promotes_a_dispatch_bound_snapshot(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "release-bound-snapshot").await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO task_run_snapshots(
                   task_id,company_id,run_id,dispatch_generation,run_status
               ) VALUES($1,$2,$3,$4,'running')"#,
        )
        .bind(task_id)
        .bind(company_id)
        .bind(run_id)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        finalize_run_snapshot_on_release(&mut tx, task_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let snapshot: (String, Option<DateTime<Utc>>) = sqlx::query_as(
            "SELECT run_status,finished_at FROM task_run_snapshots WHERE task_id=$1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(snapshot, ("running".into(), None));
    }

    async fn owner_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        principal_headers(pool, company_id, name, "owner").await
    }

    async fn principal_headers(
        pool: &PgPool,
        company_id: Uuid,
        name: &str,
        role: &str,
    ) -> HeaderMap {
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,$2,$3) RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .bind(role)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsm-task-owner-{name}-{}", Uuid::new_v4());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(owner_id)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: a live token is no longer authority on its
        // own — the principal needs a scoped delegation from an owner/admin.
        delegate_task_scope(pool, company_id, name, owner_id).await;
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }

    /// Grant `company_os:tasks` to a company_agent grantee. The grantor is a
    /// dedicated owner agent because the delegation lookup requires the
    /// grantor to be an ACTIVE company_agent whose role is owner or admin.
    async fn delegate_task_scope(pool: &PgPool, company_id: Uuid, grantee: &str, grantee_id: Uuid) {
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(grantee)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(grantee_id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Seed a fully governed company_agent principal (agent + token +
    /// `company_os:tasks` delegation) and return its header map. Used by tests
    /// that previously called handlers with a bare `HeaderMap::new()`, which
    /// stopped being mutation authority under tbh.1's fail-closed default.
    async fn governed_task_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_tasks_{}_{}", name, Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(agent_id)
        .execute(pool)
        .await
        .unwrap();
        delegate_task_scope(pool, company_id, name, agent_id).await;
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    }

    fn promoted_overlay(
        source_run_id: Uuid,
        proposed_by: &str,
        verified_by: Option<&str>,
        promote: bool,
    ) -> PostHarnessOverlayBody {
        let mut meta = json!({
            "artifact_kind": "harness_overlay",
            "schema_version": "1",
            "source_run_id": source_run_id,
            "proposed_by": proposed_by,
            "promote": promote,
        });
        if let Some(verified_by) = verified_by {
            meta["verified_by"] = json!(verified_by);
        }
        PostHarnessOverlayBody {
            apply: Some(ApplyHarnessOverlayBody {
                text: "promoted instruction".to_string(),
                overlay_id: Some("auth-test".to_string()),
                meta: Some(meta),
            }),
            clear: false,
            overlay_id: None,
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn promoted_overlay_requires_the_authenticated_distinct_verifier(pool: PgPool) {
        let (company_id, task_id) =
            test_company_and_task(&pool, "promoted-overlay-verifier-auth").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-promoted-overlay-verifier-auth"),
            Some(pool.clone()),
        );
        let headers = principal_headers(&pool, company_id, "candidate-a", "worker").await;
        let source_run_id = Uuid::new_v4();
        let mut fake_meta = json!({
            "artifact_kind":"harness_overlay",
            "schema_version":"1",
            "source_run_id":source_run_id,
            "overlay_id":"forged-note",
            "proposed_by":"other-agent",
        });
        let fake_digest = overlay_proposal_digest("promoted instruction", &fake_meta);
        fake_meta["proposal_digest"] = json!(fake_digest);
        let _ = post_task_stigmergic_note(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(PostStigmergicNoteBody {
                text: "promoted instruction".to_string(),
                actor: "candidate-a".to_string(),
                meta: Some(fake_meta),
            }),
        )
        .await
        .expect("ordinary note may carry arbitrary metadata");
        let mut fake_promotion = promoted_overlay(source_run_id, "other-agent", None, true);
        let fake_apply = fake_promotion.apply.as_mut().expect("overlay apply");
        fake_apply.overlay_id = Some("forged-note".to_string());
        fake_apply.meta.as_mut().expect("overlay meta")["overlay_id"] = json!("forged-note");
        let forged_note = post_task_harness_overlay(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(fake_promotion),
        )
        .await
        .expect_err("ordinary context notes cannot forge proposal authority");
        assert_eq!(forged_note.0, StatusCode::CONFLICT);

        let _ = post_task_harness_overlay(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(promoted_overlay(source_run_id, "candidate-a", None, false)),
        )
        .await
        .expect("authenticated proposer records the exact overlay first");

        let missing = post_task_harness_overlay(
            State(state.clone()),
            Path(task_id),
            HeaderMap::new(),
            Json(promoted_overlay(
                source_run_id,
                "candidate-a",
                Some("operator"),
                true,
            )),
        )
        .await
        .expect_err("promotion cannot rely on an unauthenticated operator string");
        assert_eq!(missing.0, StatusCode::UNAUTHORIZED);

        let forged = post_task_harness_overlay(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(promoted_overlay(
                source_run_id,
                "candidate-a",
                Some("operator"),
                true,
            )),
        )
        .await
        .expect_err("submitted verifier cannot replace the token principal");
        assert_eq!(forged.0, StatusCode::FORBIDDEN);

        let self_review = post_task_harness_overlay(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(promoted_overlay(source_run_id, "candidate-a", None, true)),
        )
        .await
        .expect_err("the authenticated proposer cannot promote its own artifact");
        assert_eq!(self_review.0, StatusCode::FORBIDDEN);
        let proposer_principal_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='candidate-a'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("proposal principal id");
        sqlx::query("UPDATE company_agents SET name='candidate-renamed' WHERE id=$1")
            .bind(proposer_principal_id)
            .execute(&pool)
            .await
            .expect("rename proposer");
        let renamed_self_review = post_task_harness_overlay(
            State(state),
            Path(task_id),
            headers,
            Json(promoted_overlay(source_run_id, "candidate-a", None, true)),
        )
        .await
        .expect_err("renaming the proposer cannot bypass immutable distinctness");
        assert_eq!(renamed_self_review.0, StatusCode::FORBIDDEN);

        let reviewer_headers = principal_headers(&pool, company_id, "reviewer-b", "reviewer").await;
        let mut tampered = promoted_overlay(source_run_id, "candidate-a", None, true);
        tampered.apply.as_mut().expect("overlay apply").text = "different instruction".to_string();
        let payload_forgery = post_task_harness_overlay(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-promoted-overlay-payload-forgery"),
                Some(pool.clone()),
            )),
            Path(task_id),
            reviewer_headers.clone(),
            Json(tampered),
        )
        .await
        .expect_err("promotion must match the exact recorded proposal payload");
        assert_eq!(payload_forgery.0, StatusCode::CONFLICT);

        let forged_proposer = post_task_harness_overlay(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-promoted-overlay-proposer-forgery"),
                Some(pool.clone()),
            )),
            Path(task_id),
            reviewer_headers.clone(),
            Json(promoted_overlay(source_run_id, "attacker", None, true)),
        )
        .await
        .expect_err("submitted proposer cannot replace the source-run principal");
        assert_eq!(forged_proposer.0, StatusCode::FORBIDDEN);

        let _ = post_task_harness_overlay(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-promoted-overlay-verifier-success"),
                Some(pool.clone()),
            )),
            Path(task_id),
            reviewer_headers,
            Json(promoted_overlay(source_run_id, "candidate-a", None, true)),
        )
        .await
        .expect("distinct authenticated reviewer succeeds");
        let SqlxJson(notes): SqlxJson<Value> =
            sqlx::query_scalar("SELECT context_notes FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("stored overlay");
        assert_eq!(
            notes
                .as_array()
                .and_then(|items| items.last())
                .and_then(|item| item.pointer("/meta/verified_by"))
                .and_then(Value::as_str),
            Some("reviewer-b")
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn task_mutations_require_principal_token_when_policy_requires_it(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-mutation-auth").await;
        seed_active_test_agent(&pool, company_id, "attacker").await;
        sqlx::query(
            r#"UPDATE companies
               SET metadata = jsonb_set(
                   metadata,
                   '{work_package_policy}',
                   COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                       || jsonb_build_object('require_principal_token', true),
                   true
               )
               WHERE id = $1"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-mutation-auth"),
            Some(pool),
        );

        let cases = [
            (
                "sla",
                Method::PATCH,
                format!("/api/company/tasks/{task_id}/sla"),
                json!({}),
            ),
            (
                "requires-human",
                Method::POST,
                format!("/api/company/tasks/{task_id}/requires-human"),
                json!({"requires_human": true, "actor": "attacker"}),
            ),
            (
                "checkout",
                Method::POST,
                format!("/api/company/tasks/{task_id}/checkout"),
                json!({"agent_ref": "attacker"}),
            ),
            (
                "release",
                Method::POST,
                format!("/api/company/tasks/{task_id}/release"),
                json!({"actor": "attacker"}),
            ),
            (
                "state",
                Method::PATCH,
                format!("/api/company/tasks/{task_id}/state"),
                json!({"state": "done", "actor": "attacker"}),
            ),
            (
                "terminal-break-glass",
                Method::POST,
                format!("/api/company/tasks/{task_id}/terminal-break-glass"),
                json!({
                    "state":"done",
                    "expected_run_id":Uuid::nil(),
                    "reason":"unauthorized test",
                    "idempotency_key":"unauthorized-break-glass",
                    "actor":"attacker"
                }),
            ),
            (
                "blocker",
                Method::PATCH,
                format!("/api/company/tasks/{task_id}/blocker"),
                json!({"actor": "attacker"}),
            ),
            (
                "stigmergic-note",
                Method::POST,
                format!("/api/company/tasks/{task_id}/stigmergic-note"),
                json!({"text": "attacker note", "actor": "attacker"}),
            ),
            (
                "harness-overlay",
                Method::POST,
                format!("/api/company/tasks/{task_id}/harness-overlay"),
                json!({"clear": true}),
            ),
            (
                "spawn-rule",
                Method::POST,
                format!("/api/company/companies/{company_id}/spawn-rules"),
                json!({"subagent_persona": "attacker"}),
            ),
            (
                "handoff",
                Method::POST,
                format!("/api/company/companies/{company_id}/tasks/{task_id}/handoffs"),
                json!({"from_agent": "attacker", "to_agent": "victim"}),
            ),
            (
                "decision",
                Method::POST,
                format!("/api/company/tasks/{task_id}/decision"),
                json!({"decision_mode": "auto", "actor": "attacker"}),
            ),
            (
                "delete",
                Method::DELETE,
                format!("/api/company/companies/{company_id}/tasks/{task_id}"),
                Value::Null,
            ),
        ];

        let mut failures = Vec::new();
        for (name, method, uri, body) in cases {
            let request = Request::builder()
                .method(method)
                .uri(uri.as_str())
                .header("content-type", "application/json")
                .body(if body.is_null() {
                    Body::empty()
                } else {
                    Body::from(body.to_string())
                })
                .unwrap();
            let status = router()
                .with_state(state.clone())
                .oneshot(request)
                .await
                .unwrap()
                .status();
            if status != StatusCode::UNAUTHORIZED {
                failures.push(format!("{name}: expected 401, got {status}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));

        let principal_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_bindings (company_id,label,runtime_kind) VALUES ($1,'task-admin','test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(state.company_db.as_ref().unwrap())
        .await
        .unwrap();
        let token = "hsmp_task_mutation_authenticated_test_token";
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'task-admin',$2,'test','agent_binding',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(principal_id)
        .execute(state.company_db.as_ref().unwrap())
        .await
        .unwrap();
        // tbh.1 fail-closed default: the authenticated half of this test needs a
        // delegation too. Grantee kind is agent_binding here (matched on label),
        // not company_agent — the delegation lookup supports both.
        {
            let pool = state.company_db.as_ref().unwrap();
            let grantor_id: Uuid = sqlx::query_scalar(
                "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
            )
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap();
            sqlx::query(
                r#"INSERT INTO company_delegations
                   (company_id,grantor,grantee,action_scope,expires_at,
                    grantor_kind,grantor_id,grantee_kind,grantee_id)
                   VALUES ($1,'delegation-root','task-admin',$2,now()+interval '1 hour',
                           'company_agent',$3,'agent_binding',$4)"#,
            )
            .bind(company_id)
            .bind(super::super::work_package_governance::SCOPE_TASKS)
            .bind(grantor_id)
            .bind(principal_id)
            .execute(pool)
            .await
            .unwrap();
        }
        let request = Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/company/tasks/{task_id}/sla"))
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token,
            )
            .body(Body::from(json!({"priority": 7}).to_string()))
            .unwrap();
        let status = router()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::OK);
        let origin = sqlx::query_scalar::<_, String>(
            "SELECT origin FROM governance_events WHERE company_id=$1 AND action='task_sla_updated' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(state.company_db.as_ref().unwrap())
        .await
        .unwrap();
        assert_eq!(origin, "system");

        let request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/api/company/companies/{company_id}/tasks/{task_id}/handoffs"
            ))
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                token,
            )
            .body(Body::from(
                json!({"from_agent":"someone-else","to_agent":"target"}).to_string(),
            ))
            .unwrap();
        let status = router()
            .with_state(state.clone())
            .oneshot(request)
            .await
            .unwrap()
            .status();
        assert_eq!(status, StatusCode::FORBIDDEN);

        let _ = release_task(
            State(state.clone()),
            Path(task_id),
            Json(ReleaseBody {
                actor: "worker-runtime".into(),
            }),
        )
        .await
        .unwrap();
        let internal_origin = sqlx::query_scalar::<_, String>(
            "SELECT origin FROM governance_events WHERE company_id=$1 AND action='release_checkout' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(state.company_db.as_ref().unwrap())
        .await
        .unwrap();
        assert_eq!(internal_origin, "system");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn task_create_context_and_spawn_require_tasks_delegation(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-delegation-scope").await;
        sqlx::query("UPDATE companies SET metadata=jsonb_set(metadata,'{work_package_policy}',COALESCE(metadata->'work_package_policy','{}'::jsonb) || jsonb_build_object('enforce_delegation',true),true) WHERE id=$1")
            .bind(company_id).execute(&pool).await.unwrap();
        let mut policy_tx = pool.begin().await.unwrap();
        assert!(delegation_enforced_tx(&mut policy_tx, company_id)
            .await
            .unwrap());
        policy_tx.rollback().await.unwrap();
        let owner_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let worker_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'worker','worker') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsmp_task_delegation_worker_test_token";
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'worker',$2,'owner','company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(token))
            .bind(worker_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO task_spawn_rules (company_id,trigger_state,max_subtasks,subagent_persona) VALUES ($1,'open',1,'worker')")
            .bind(company_id).execute(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-delegation-scope"),
            Some(pool.clone()),
        );
        let cases = [
            (
                Method::POST,
                format!("/api/company/companies/{company_id}/tasks"),
                json!({"title":"delegated create"}),
            ),
            (
                Method::PATCH,
                format!("/api/company/tasks/{task_id}/context"),
                json!({"specification":"delegated context","actor":"worker"}),
            ),
            (
                Method::POST,
                format!("/api/company/companies/{company_id}/tasks/{task_id}/spawn-subagents"),
                json!({"actor":"worker"}),
            ),
        ];
        for (method, uri, body) in &cases {
            let request = Request::builder()
                .method(method.clone())
                .uri(uri.as_str())
                .header("content-type", "application/json")
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    token,
                )
                .body(Body::from(body.to_string()))
                .unwrap();
            let status = router()
                .with_state(state.clone())
                .oneshot(request)
                .await
                .unwrap()
                .status();
            assert_eq!(status, StatusCode::FORBIDDEN, "unscoped {uri}");
        }
        sqlx::query("INSERT INTO company_delegations (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES ($1,'owner','worker',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id).bind(TASK_MUTATION_SCOPE).bind(owner_id).bind(worker_id).execute(&pool).await.unwrap();
        for (method, uri, mut body) in cases {
            if uri.ends_with("/tasks") {
                body["actor"] = json!("worker");
                body["checked_out_by"] = json!("sk_live_task_assignment_secret_123456789");
            }
            let request = Request::builder()
                .method(method)
                .uri(uri.as_str())
                .header("content-type", "application/json")
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    token,
                )
                .body(Body::from(body.to_string()))
                .unwrap();
            let status = router()
                .with_state(state.clone())
                .oneshot(request)
                .await
                .unwrap()
                .status();
            assert!(status.is_success(), "delegated {uri}: {status}");
        }
        let leaked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND checked_out_by LIKE '%sk_live_task_assignment_secret%')")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert!(!leaked);
        let stored_assignment = sqlx::query_scalar::<_, Option<String>>(
            "SELECT checked_out_by FROM tasks WHERE company_id=$1 AND title='delegated create'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored_assignment.as_deref(), Some("[redacted]"));
        let governed_receipts = sqlx::query_scalar::<_, i64>(
            r#"SELECT count(*) FROM governance_events
               WHERE company_id=$1
                 AND action IN ('task_created','task_context_updated','task_spawn_subagents')
                 AND payload#>>'{governance,scope}'=$2
                 AND payload#>>'{governance,delegation,mode}'='delegated'
                 AND origin='system'"#,
        )
        .bind(company_id)
        .bind(TASK_MUTATION_SCOPE)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(governed_receipts, 3);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn harness_constitution_spawned_subagent_cannot_delegate(pool: PgPool) {
        let (company_id, root_task_id) =
            test_company_and_task(&pool, "nested-subagent-spawn-forbidden").await;
        sqlx::query(
            "INSERT INTO task_spawn_rules (company_id,trigger_state,max_subtasks,subagent_persona) VALUES ($1,'open',1,'worker')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-nested-subagent-spawn"),
            Some(pool.clone()),
        );
        let headers = owner_headers(&pool, company_id, "operator").await;
        let spawned = spawn_subagent_tasks(
            State(state.clone()),
            headers.clone(),
            Path((company_id, root_task_id)),
            Json(SpawnSubagentsBody {
                actor: "operator".into(),
            }),
        )
        .await
        .expect("root task may spawn one level");
        let child_id = spawned.0["spawned"][0]["id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("spawned child id");

        let refusal = spawn_subagent_tasks(
            State(state.clone()),
            headers.clone(),
            Path((company_id, child_id)),
            Json(SpawnSubagentsBody {
                actor: "operator".into(),
            }),
        )
        .await
        .expect_err("subagent must not spawn another subagent");
        assert_eq!(refusal.0, StatusCode::CONFLICT);
        assert_eq!(refusal.1 .0["code"], "nested_subagent_spawn_forbidden");

        let create_request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/company/companies/{company_id}/tasks"))
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                headers
                    .get(super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
                    .unwrap()
                    .clone(),
            )
            .body(Body::from(
                json!({
                    "title":"delegation bypass",
                    "execution_task_id":child_id,
                    "due_at":"2026-08-02T12:00:00Z",
                    "priority":50
                })
                .to_string(),
            ))
            .unwrap();
        let create_status = router()
            .with_state(state)
            .oneshot(create_request)
            .await
            .unwrap()
            .status();
        assert_eq!(create_status, StatusCode::CONFLICT);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn keyed_task_create_handoff_and_requires_human_do_not_repeat_mutations(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-retry-idempotency").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-retry-idempotency"),
            Some(pool.clone()),
        );
        // tbh.1 fail-closed default: these routes go through the full router,
        // so each request must carry a governed principal token. The handoff
        // route additionally requires the authenticated actor to be the sender
        // or an owner/admin, so this operator is seeded privileged.
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        sqlx::query("UPDATE company_agents SET role='owner' WHERE company_id=$1 AND name='operator'")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        let principal_token = governed
            .get(super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let cases = [
            (
                "create",
                Method::POST,
                format!("/api/company/companies/{company_id}/tasks"),
                json!({"title":"one keyed task"}),
            ),
            (
                "handoff",
                Method::POST,
                format!("/api/company/companies/{company_id}/tasks/{task_id}/handoffs"),
                json!({"from_agent":"sender","to_agent":"recipient"}),
            ),
            (
                "requires-human",
                Method::POST,
                format!("/api/company/tasks/{task_id}/requires-human"),
                json!({"requires_human":true,"reason":"keyed"}),
            ),
        ];
        for (name, method, uri, body) in cases {
            for expected in [StatusCode::CREATED, StatusCode::CONFLICT] {
                let request = Request::builder()
                    .method(method.clone())
                    .uri(uri.as_str())
                    .header("content-type", "application/json")
                    .header("Idempotency-Key", format!("{name}-key"))
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        principal_token.as_str(),
                    )
                    .body(Body::from(body.to_string()))
                    .unwrap();
                let status = router()
                    .with_state(state.clone())
                    .oneshot(request)
                    .await
                    .unwrap()
                    .status();
                let expected =
                    if matches!(name, "create" | "handoff") && expected == StatusCode::CREATED {
                        StatusCode::CREATED
                    } else if expected == StatusCode::CREATED {
                        StatusCode::OK
                    } else {
                        expected
                    };
                assert_eq!(status, expected, "{name}");
            }
        }
        let created: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id=$1 AND title='one keyed task'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let handoffs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_handoffs WHERE company_id=$1 AND task_id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let reason: Option<String> =
            sqlx::query_scalar("SELECT status_reason FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(created, 1);
        assert_eq!(handoffs, 1);
        assert_eq!(
            reason
                .unwrap_or_default()
                .matches("human_queue:keyed")
                .count(),
            1
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn checkout_snapshot_failure_rolls_back_checkout(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "checkout-snapshot-atomic").await;
        seed_active_test_agent(&pool, company_id, "worker").await;
        sqlx::query("DROP TABLE task_run_snapshots")
            .execute(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-checkout-snapshot-atomic"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "worker").await;
        let result = checkout_task(
            State(state),
            Path(task_id),
            governed.clone(),
            Json(CheckoutBody {
                agent_ref: "worker".into(),
                ttl_sec: 3600,
            }),
        )
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::INTERNAL_SERVER_ERROR);
        let checkout: Option<String> =
            sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(checkout.is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn checkout_refuses_unfinished_dependency_and_records_reason(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "checkout-dependency-gate").await;
        seed_active_test_agent(&pool, company_id, "worker").await;
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Required predecessor','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-checkout-dependency-gate"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "worker").await;
        let refused = checkout_task(
            State(state.clone()),
            Path(task_id),
            governed.clone(),
            Json(CheckoutBody {
                agent_ref: "worker".into(),
                ttl_sec: 3600,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["reason"], "dependency_blocked");
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(task_state, "open");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_admission_refused' AND payload->>'reason'='dependency_blocked'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);

        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(predecessor)
            .execute(&pool)
            .await
            .unwrap();
        let admitted = checkout_task(
            State(state),
            Path(task_id),
            governed.clone(),
            Json(CheckoutBody {
                agent_ref: "worker".into(),
                ttl_sec: 3600,
            }),
        )
        .await
        .unwrap();
        assert_eq!(admitted.0["task"]["state"], "in_progress");
        assert_eq!(
            admitted.0["agent_run_profile"]["resolved"],
            serde_json::Value::Bool(true)
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn task_creation_redacts_input_and_stamps_governance_context(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('task-governance', 'Task Governance') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-governance"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        // A real credential shape (known prefix): scrubbed from functional fields
        // and receipts by deterministic redaction. Legitimate high-entropy
        // identifiers (addresses, hashes) are intentionally preserved — see the
        // redact_text unit tests in work_package_governance.
        let secret = "sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
        let created = create_task(
            State(state),
            Path(company_id),
            governed.clone(),
            Json(CreateTaskBody {
                title: format!("Investigate {secret}"),
                specification: Some(format!("Trace the failing integration with {secret}.")),
                workspace_attachment_paths: None,
                capability_refs: None,
                source: Some("operator".into()),
                source_ref: None,
                intent: None,
                project_hint: None,
                customer_hint: None,
                evidence_refs: None,
                dedupe_keys: None,
                tags: None,
                primary_goal_id: None,
                project_id: None,
                owner_persona: Some("operator".into()),
                actor: None,
                checked_out_by: None,
                parent_task_id: None,
                execution_task_id: None,
                spawned_by_rule_id: None,
                blocked_by_task_id: None,
                due_at: None,
                priority: None,
            }),
        )
        .await
        .expect("task created")
        .1;
        assert!(!created["task"]["title"].as_str().unwrap().contains(secret));
        let payload = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='task_created' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .0;
        assert!(!payload.to_string().contains(secret));
        // tbh.1 fail-closed default: task creation now requires a governed
        // principal, so the receipt records a registered agent. The old
        // "unverified" actor_kind was only reachable while a tokenless caller
        // could still mutate — that posture is gone.
        assert_eq!(
            payload["governance"]["identity"]["actor_kind"],
            json!("registered_agent")
        );
        assert!(payload["governance"]["auth_mode"].is_string());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn duplicate_task_decision_does_not_mutate_task(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-idempotency").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-idempotency"),
            Some(pool.clone()),
        );
        let mut headers = owner_headers(&pool, company_id, "operator").await;
        headers.insert("Idempotency-Key", "same-decision".parse().unwrap());

        let _ = post_task_decision(
            State(state.clone()),
            headers.clone(),
            Path(task_id),
            Json(PostTaskDecisionBody {
                decision_mode: "auto".into(),
                actor: "operator".into(),
                reason: "first".into(),
            }),
        )
        .await
        .expect("first decision succeeds");

        let duplicate = post_task_decision(
            State(state),
            headers,
            Path(task_id),
            Json(PostTaskDecisionBody {
                decision_mode: "blocked".into(),
                actor: "operator".into(),
                reason: "must not apply".into(),
            }),
        )
        .await;
        assert_eq!(duplicate.unwrap_err().0, StatusCode::CONFLICT);
        let stored: (String, Option<String>) =
            sqlx::query_as("SELECT state, status_reason FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored.0, "open");
        assert_eq!(stored.1.as_deref(), Some("policy:auto:first"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recovery_proposal_decisions_append_atomic_lifecycle_events(pool: PgPool) {
        let (company_id, failed_task_id) =
            test_company_and_task(&pool, "recovery-decision-events").await;
        let approved_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,state,display_number,parent_task_id,
                                  requires_human,capability_refs)
               VALUES($1,'Approve recovery','waiting_admin',2,$2,true,
                      '[{"kind":"replanner","ref":"replan_proposal"}]')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(failed_task_id)
        .fetch_one(&pool)
        .await
        .expect("approved proposal");
        let refused_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,state,display_number,parent_task_id,
                                  requires_human,capability_refs)
               VALUES($1,'Refuse recovery','waiting_admin',3,$2,true,
                      '[{"kind":"replanner","ref":"replan_proposal"}]')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(failed_task_id)
        .fetch_one(&pool)
        .await
        .expect("refused proposal");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-recovery-decision-events"),
            Some(pool.clone()),
        );
        let headers = owner_headers(&pool, company_id, "owner").await;

        let approved = post_task_decision(
            State(state.clone()),
            headers.clone(),
            Path(approved_id),
            Json(PostTaskDecisionBody {
                decision_mode: "auto".into(),
                actor: "owner".into(),
                reason: "retry".into(),
            }),
        )
        .await
        .expect("approve recovery");
        assert_eq!(approved.0["task"]["state"], "in_progress");
        assert_eq!(approved.0["task"]["requires_human"], false);
        let _ = post_task_decision(
            State(state),
            headers,
            Path(refused_id),
            Json(PostTaskDecisionBody {
                decision_mode: "blocked".into(),
                actor: "owner".into(),
                reason: "operator refused stale recovery".into(),
            }),
        )
        .await
        .expect("refuse recovery");

        let events: Vec<(Uuid, String, String)> = sqlx::query_as(
            r#"SELECT task_id,event_type,actor FROM task_events
               WHERE task_id=ANY($1) ORDER BY task_id,event_type"#,
        )
        .bind(vec![approved_id, refused_id])
        .fetch_all(&pool)
        .await
        .expect("decision events");
        assert!(events.contains(&(
            approved_id,
            "recovery_proposal_approved".to_string(),
            "owner".to_string()
        )));
        assert!(events.contains(&(
            refused_id,
            "recovery_proposal_refused".to_string(),
            "owner".to_string()
        )));
        let queued: (String, String, i32) = sqlx::query_as(
            "SELECT action,status,attempt_count FROM company_recovery_execution_outbox WHERE proposal_task_id=$1",
        )
        .bind(approved_id)
        .fetch_one(&pool)
        .await
        .expect("approved recovery was enqueued atomically");
        assert_eq!(queued, ("retry".into(), "pending".into(), 0));

        super::super::replanner::replanner_tick(&pool)
            .await
            .expect("automatic recovery drain");
        super::super::replanner::replanner_tick(&pool)
            .await
            .expect("idempotent automatic recovery drain");
        let settled: (String, String, i32, Option<Uuid>) = sqlx::query_as(
            r#"SELECT proposal.state,outbox.status,outbox.attempt_count,outbox.lease_generation
                 FROM tasks proposal
                 JOIN company_recovery_execution_outbox outbox
                   ON outbox.proposal_task_id=proposal.id
                WHERE proposal.id=$1"#,
        )
        .bind(approved_id)
        .fetch_one(&pool)
        .await
        .expect("settled recovery");
        assert_eq!(settled, ("done".into(), "applied".into(), 1, None));
        let applied_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='recovery_proposal_applied'",
        )
        .bind(approved_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(applied_events, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn human_decision_auto_release_uses_readiness_before_claim_settlement(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "decision-linked-readiness").await;
        crate::company_os::bead_correlation::link_bead_to_task(
            &pool,
            company_id,
            "hsm-decision-linked-readiness",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE tasks SET state='waiting_admin',requires_human=true WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let headers = owner_headers(&pool, company_id, "owner").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-decision-linked-readiness"),
            Some(pool.clone()),
        );

        let released = post_task_decision(
            State(state),
            headers,
            Path(task_id),
            Json(PostTaskDecisionBody {
                decision_mode: "auto".into(),
                actor: "owner".into(),
                reason: "release linked work for server-owned claim preparation".into(),
            }),
        )
        .await
        .expect("readiness permits release before external claim settlement");

        assert_eq!(released.0["task"]["state"], "open");
        assert_eq!(released.0["task"]["requires_human"], false);
        let claim_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1 AND task_id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            claim_count, 0,
            "readiness must not prepare or settle a claim"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn human_decision_cannot_release_a_dependency_blocked_task(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "decision-dependency-gate").await;
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'unfinished','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE tasks SET state='waiting_admin',requires_human=true WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let headers = owner_headers(&pool, company_id, "owner").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-decision-dependency-gate"),
            Some(pool.clone()),
        );
        let denied = post_task_decision(
            State(state),
            headers,
            Path(task_id),
            Json(PostTaskDecisionBody {
                decision_mode: "auto".into(),
                actor: "owner".into(),
                reason: "release".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(denied.0, StatusCode::CONFLICT);
        assert_eq!(denied.1 .0["reason"], "dependency_blocked");
        let state_and_gate: (String, bool) =
            sqlx::query_as("SELECT state,requires_human FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(state_and_gate, ("waiting_admin".to_string(), true));
        let refusals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='task_admission_refused' AND payload->>'reason'='dependency_blocked'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(refusals, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn direct_in_progress_and_unauthenticated_human_release_are_refused(pool: PgPool) {
        let (_, task_id) = test_company_and_task(&pool, "task-transition-authority").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-transition-authority"),
            Some(pool.clone()),
        );
        let direct = patch_task_state(
            State(state.clone()),
            Path(task_id),
            HeaderMap::new(),
            Json(PatchTaskStateBody {
                state: "in_progress".into(),
                actor: "operator".into(),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(direct.0, StatusCode::CONFLICT);
        sqlx::query("UPDATE tasks SET requires_human=true,state='waiting_admin' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let release = post_task_requires_human(
            State(state),
            Path(task_id),
            HeaderMap::new(),
            Json(PostRequiresHumanBody {
                requires_human: false,
                actor: "forged-owner".into(),
                reason: "release".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(release.0, StatusCode::UNAUTHORIZED);
        let still_gated: bool = sqlx::query_scalar("SELECT requires_human FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(still_gated);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn direct_authoritative_state_requires_an_authenticated_owner_or_admin(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-direct-state-role").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-direct-state-role"),
            Some(pool.clone()),
        );
        let worker_headers = principal_headers(&pool, company_id, "worker", "worker").await;
        let denied = patch_task_state(
            State(state.clone()),
            Path(task_id),
            worker_headers,
            Json(PatchTaskStateBody {
                state: "done".into(),
                actor: "worker".into(),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        let owner_headers = owner_headers(&pool, company_id, "owner").await;
        let closed = patch_task_state(
            State(state),
            Path(task_id),
            owner_headers,
            Json(PatchTaskStateBody {
                state: "done".into(),
                actor: "owner".into(),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
        assert_eq!(closed.0["task"]["state"], "done");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_state_patch_is_snapshot_cas_revisioned_and_atomic(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "projection-state-cas").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-projection-state-cas"),
            Some(pool.clone()),
        );
        let headers = owner_headers(&pool, company_id, "owner").await;
        let stale = patch_task_state(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(PatchTaskStateBody {
                state: "blocked".into(),
                actor: "owner".into(),
                expected_state: Some("waiting_admin".into()),
                reason: Some("stale projection".into()),
                source_revision: Some("git:stale;bead:stale".into()),
            }),
        )
        .await
        .expect_err("stale snapshot must not mutate task state");
        assert_eq!(stale.0, StatusCode::CONFLICT);
        assert_eq!(stale.1 .0["code"], "task_state_snapshot_stale");

        let revision = "git:0123456789abcdef0123456789abcdef01234567;bead:2026-07-30T12:00:00Z";
        let _ = patch_task_state(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(PatchTaskStateBody {
                state: "blocked".into(),
                actor: "owner".into(),
                expected_state: Some("open".into()),
                reason: Some("canonical full-snapshot projection".into()),
                source_revision: Some(revision.into()),
            }),
        )
        .await
        .expect("fresh projection transition");

        let receipt_payload: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT payload FROM governance_events
               WHERE company_id=$1 AND subject_id=$2 AND action='task_state_changed'
               ORDER BY created_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("projection receipt");
        let event_payload: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT payload FROM task_events
               WHERE company_id=$1 AND task_id=$2 AND event_type='state_change'
               ORDER BY seq DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("projection task event");
        for payload in [&receipt_payload.0, &event_payload.0] {
            assert_eq!(payload["from"], "open");
            assert_eq!(payload["to"], "blocked");
            assert_eq!(payload["source_revision"], revision);
        }

        sqlx::raw_sql(
            r#"CREATE FUNCTION fail_projection_state_event() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   RAISE EXCEPTION 'forced projection state event failure';
               END
               $$;
               CREATE TRIGGER fail_projection_state_event
                   BEFORE INSERT ON task_events
                   FOR EACH ROW EXECUTE FUNCTION fail_projection_state_event();"#,
        )
        .execute(&pool)
        .await
        .expect("install failing task-event trigger");
        let failed = patch_task_state(
            State(state),
            Path(task_id),
            headers,
            Json(PatchTaskStateBody {
                state: "cancelled".into(),
                actor: "owner".into(),
                expected_state: Some("blocked".into()),
                reason: Some("must roll back".into()),
                source_revision: Some("git:rollback;bead:rollback".into()),
            }),
        )
        .await
        .expect_err("event failure must abort the whole transition");
        assert_eq!(failed.0, StatusCode::INTERNAL_SERVER_ERROR);

        let persisted_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load task after rollback");
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_state_changed'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count transition receipts");
        assert_eq!(persisted_state, "blocked");
        assert_eq!(receipt_count, 1, "failed transition receipt must roll back");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn exact_terminal_state_patch_replays_without_duplicate_evidence(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-terminal-replay").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-terminal-replay"),
            Some(pool.clone()),
        );
        let headers = owner_headers(&pool, company_id, "owner").await;
        let request = || PatchTaskStateBody {
            state: "done".into(),
            actor: "owner".into(),
            ..Default::default()
        };
        let first = patch_task_state(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(request()),
        )
        .await
        .unwrap();
        assert_eq!(first.0["idempotent"], false);
        let replay = patch_task_state(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(request()),
        )
        .await
        .unwrap();
        assert_eq!(replay.0["idempotent"], true);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_state_changed'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='state_change'",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((receipts, events), (1, 1));

        let conflict = patch_task_state(
            State(state),
            Path(task_id),
            headers,
            Json(PatchTaskStateBody {
                state: "closed".into(),
                actor: "owner".into(),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(conflict.1 .0["current_state"], "done");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn linked_direct_terminal_refuses_and_named_break_glass_is_receipted(pool: PgPool) {
        let (company_id, task_id) =
            test_company_and_task(&pool, "task-linked-terminal-break-glass").await;
        crate::company_os::bead_correlation::link_bead_to_task(
            &pool,
            company_id,
            "hsm-task-linked-terminal-break-glass",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let headers = owner_headers(&pool, company_id, "owner").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-linked-terminal-break-glass"),
            Some(pool.clone()),
        );

        let refused = patch_task_state(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(PatchTaskStateBody {
                state: "done".into(),
                actor: "owner".into(),
                ..Default::default()
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["code"], "external_close_unsettled");

        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE company_id=$1 AND id=$3",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();

        let request = || TerminalBreakGlassBody {
            state: "done".into(),
            reason: "owner accepts the explicit external-close inconsistency".into(),
            idempotency_key: "linked-terminal-break-glass-1".into(),
            expected_run_id: run_id,
            actor: "owner".into(),
        };
        let created = post_task_terminal_break_glass(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(request()),
        )
        .await
        .unwrap();
        assert_eq!(created.0, StatusCode::CREATED);
        assert_eq!(created.1["state"], "done");
        assert_eq!(created.1["created"], true);

        let replay =
            post_task_terminal_break_glass(State(state), Path(task_id), headers, Json(request()))
                .await
                .unwrap();
        assert_eq!(replay.0, StatusCode::OK);
        assert_eq!(replay.1["created"], false);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='authored_linked_terminal_break_glass' AND severity='warn'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn task_creation_rejects_cross_company_parent(pool: PgPool) {
        let (company_id, _) = test_company_and_task(&pool, "task-parent-local").await;
        let (_, foreign_task_id) = test_company_and_task(&pool, "task-parent-foreign").await;
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-parent-scope"),
            Some(pool),
        );
        let result = create_task(
            State(state),
            Path(company_id),
            governed.clone(),
            Json(CreateTaskBody {
                title: "child".into(),
                specification: None,
                workspace_attachment_paths: None,
                capability_refs: None,
                source: None,
                source_ref: None,
                intent: None,
                project_hint: None,
                customer_hint: None,
                evidence_refs: None,
                dedupe_keys: None,
                tags: None,
                primary_goal_id: None,
                project_id: None,
                owner_persona: None,
                actor: None,
                checked_out_by: None,
                parent_task_id: Some(foreign_task_id),
                execution_task_id: None,
                spawned_by_rule_id: None,
                blocked_by_task_id: None,
                due_at: None,
                priority: None,
            }),
        )
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::BAD_REQUEST);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn free_text_reviewer_cannot_review_handoff(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "handoff-auth").await;
        let handoff_id = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO task_handoffs
               (company_id, task_id, from_agent, to_agent, handoff_contract, review_contract)
               VALUES ($1,$2,'worker-a','worker-b','{}','{}') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-handoff-auth"),
            Some(pool),
        );
        let result = review_task_handoff(
            State(state),
            Path(handoff_id),
            HeaderMap::new(),
            Json(ReviewTaskHandoffBody {
                decision: "accept".into(),
                reviewer: "made-up-reviewer".into(),
                notes: String::new(),
            }),
        )
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn authenticated_non_recipient_cannot_review_handoff(pool: PgPool) {
        let (company_id, task_id) =
            test_company_and_task(&pool, "handoff-recipient-authority").await;
        let principal_id = sqlx::query_scalar::<_, Uuid>("INSERT INTO agent_bindings (company_id,label,runtime_kind) VALUES ($1,'stranger','test') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsm_principal_handoff_stranger_test";
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'stranger',$2,'test','agent_binding',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(token))
            .bind(principal_id)
            .execute(&pool).await.unwrap();
        let handoff_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO task_handoffs (company_id,task_id,from_agent,to_agent) VALUES ($1,$2,'worker-a','worker-b') RETURNING id",
        ).bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-handoff-recipient-authority"),
            Some(pool),
        );
        let result = review_task_handoff(
            State(state),
            Path(handoff_id),
            headers,
            Json(ReviewTaskHandoffBody {
                decision: "accept".into(),
                reviewer: "stranger".into(),
                notes: String::new(),
            }),
        )
        .await;
        assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn handoff_review_obeys_tasks_delegation_policy(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "handoff-review-delegation").await;
        sqlx::query("UPDATE companies SET metadata=jsonb_set(metadata,'{work_package_policy}',COALESCE(metadata->'work_package_policy','{}'::jsonb) || jsonb_build_object('enforce_delegation',true),true) WHERE id=$1")
            .bind(company_id).execute(&pool).await.unwrap();
        let owner_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'owner','owner') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let recipient_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents (company_id,name,role) VALUES ($1,'recipient','worker') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let token = "hsmp_handoff_review_delegation_token";
        sqlx::query("INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES ($1,'recipient',$2,'owner','company_agent',$3)")
            .bind(company_id).bind(super::super::work_package_governance::hash_principal_token(token)).bind(recipient_id).execute(&pool).await.unwrap();
        let handoff_id: Uuid = sqlx::query_scalar("INSERT INTO task_handoffs (company_id,task_id,from_agent,to_agent) VALUES ($1,$2,'sender','recipient') RETURNING id")
            .bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-handoff-review-delegation"),
            Some(pool.clone()),
        );
        let review = || ReviewTaskHandoffBody {
            decision: "accept".into(),
            reviewer: "recipient".into(),
            notes: String::new(),
        };
        let denied = review_task_handoff(
            State(state.clone()),
            Path(handoff_id),
            headers.clone(),
            Json(review()),
        )
        .await;
        assert_eq!(denied.unwrap_err().0, StatusCode::FORBIDDEN);
        sqlx::query("INSERT INTO company_delegations (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES ($1,'owner','recipient',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id).bind(TASK_MUTATION_SCOPE).bind(owner_id).bind(recipient_id).execute(&pool).await.unwrap();
        let _ = review_task_handoff(State(state), Path(handoff_id), headers, Json(review()))
            .await
            .unwrap();
        let payload: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action='handoff_review'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(payload.0["governance"]["scope"], TASK_MUTATION_SCOPE);
        assert_eq!(payload.0["governance"]["delegation"]["mode"], "delegated");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn spawn_rule_redacts_contracts_before_storage_and_projection(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('spawn-redaction','Spawn Redaction') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-spawn-redaction"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        let secret = "sk_live_spawn_rule_secret_123456789";
        let created = create_spawn_rule(
            State(state.clone()),
            Path(company_id),
            governed.clone(),
            Json(CreateSpawnRuleBody {
                trigger_state: "open".into(),
                title_pattern: Some(format!("launch {secret}")),
                owner_persona: Some("operator".into()),
                max_subtasks: 2,
                subagent_persona: "worker".into(),
                handoff_contract: json!({"api_key":secret}),
                review_contract: json!({"evidence":format!("Bearer {secret}")}),
            }),
        )
        .await
        .expect("spawn rule created")
        .1
         .0;
        assert!(!created.to_string().contains(secret));
        let stored: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object('handoff',handoff_contract,'review',review_contract,'title',title_pattern) FROM task_spawn_rules WHERE company_id=$1",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        assert!(!stored.0.to_string().contains(secret));
        let listed = list_spawn_rules(State(state), Path(company_id))
            .await
            .unwrap()
            .0;
        assert!(!listed.to_string().contains(secret));
    }

    async fn install_slow_task_update_trigger(pool: &PgPool) {
        sqlx::query(
            r#"CREATE OR REPLACE FUNCTION test_slow_task_update() RETURNS trigger AS $$
               BEGIN
                 PERFORM pg_sleep(0.2);
                 RETURN NEW;
               END;
               $$ LANGUAGE plpgsql"#,
        )
        .execute(pool)
        .await
        .expect("install slow task update function");
        sqlx::query(
            r#"CREATE TRIGGER test_slow_task_update_trigger
               BEFORE UPDATE ON tasks
               FOR EACH ROW EXECUTE FUNCTION test_slow_task_update()"#,
        )
        .execute(pool)
        .await
        .expect("install slow task update trigger");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_stigmergic_notes_preserve_both_accepted_writes(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-note-concurrency").await;
        install_slow_task_update_trigger(&pool).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-note-concurrency"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        let first = post_task_stigmergic_note(
            State(state.clone()),
            Path(task_id),
            governed.clone(),
            Json(PostStigmergicNoteBody {
                text: "first concurrent note".into(),
                actor: "operator".into(),
                meta: None,
            }),
        );
        let second = post_task_stigmergic_note(
            State(state),
            Path(task_id),
            governed.clone(),
            Json(PostStigmergicNoteBody {
                text: "second concurrent note".into(),
                actor: "operator".into(),
                meta: None,
            }),
        );
        let (first, second) = tokio::join!(first, second);
        let _ = first.expect("first note accepted");
        let _ = second.expect("second note accepted");

        let notes: SqlxJson<Value> =
            sqlx::query_scalar("SELECT context_notes FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("stored notes");
        let rendered = notes.0.to_string();
        assert!(rendered.contains("first concurrent note"), "{rendered}");
        assert!(rendered.contains("second concurrent note"), "{rendered}");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_blocker_updates_cannot_jointly_create_a_cycle(pool: PgPool) {
        let (company_id, task_a) = test_company_and_task(&pool, "task-blocker-concurrency").await;
        let task_b: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'task b',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        install_slow_task_update_trigger(&pool).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-blocker-concurrency"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        let a_on_b = patch_task_blocker(
            State(state.clone()),
            Path(task_a),
            governed.clone(),
            Json(PatchTaskBlockerBody {
                blocked_by_task_id: Some(task_b),
                actor: "operator".into(),
            }),
        );
        let b_on_a = patch_task_blocker(
            State(state),
            Path(task_b),
            governed.clone(),
            Json(PatchTaskBlockerBody {
                blocked_by_task_id: Some(task_a),
                actor: "operator".into(),
            }),
        );
        let (a_result, b_result) = tokio::join!(a_on_b, b_on_a);
        let successes = usize::from(a_result.is_ok()) + usize::from(b_result.is_ok());
        assert_eq!(successes, 1, "exactly one edge may commit");
        let rejected = a_result.err().or_else(|| b_result.err()).unwrap();
        assert_eq!(rejected.0, StatusCode::BAD_REQUEST);

        let creates_cycle: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM tasks a JOIN tasks b ON a.blocked_by_task_id=b.id
                 WHERE a.id=$1 AND b.blocked_by_task_id=a.id
               )"#,
        )
        .bind(task_a)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!creates_cycle);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stigmergic_event_never_persists_an_unknown_prefix_secret(pool: PgPool) {
        let (company_id, task_id) = test_company_and_task(&pool, "task-note-event-redaction").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-task-note-event-redaction"),
            Some(pool.clone()),
        );
        let governed = governed_task_headers(&pool, company_id, "operator").await;
        let secret = "aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
        let _ = post_task_stigmergic_note(
            State(state),
            Path(task_id),
            governed.clone(),
            Json(PostStigmergicNoteBody {
                text: format!("credential observed: {secret}"),
                actor: "operator".into(),
                meta: None,
            }),
        )
        .await
        .expect("note accepted");

        let payload: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1 AND event_type='stigmergic_note' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("stigmergic task event");
        assert!(
            !payload.0.to_string().contains(secret),
            "secret leaked: {}",
            payload.0
        );
    }

    async fn seed_pending_recovery_execution(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let (company_id, failed_task_id) = test_company_and_task(pool, slug).await;
        let proposal_task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(
                   company_id,title,state,display_number,parent_task_id,requires_human,capability_refs
               ) VALUES(
                   $1,'Recovery proposal','in_progress',2,$2,false,
                   '[{"kind":"replanner","ref":"replan_proposal"}]'::jsonb
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(failed_task_id)
        .fetch_one(pool)
        .await
        .expect("seed recovery proposal");
        let approval = super::super::execution_log::append(
            pool,
            proposal_task_id,
            company_id,
            "recovery_proposal_approved",
            "owner",
            json!({
                "failed_task_id":failed_task_id,
                "proposal_task_id":proposal_task_id,
                "recovery":"retry",
            }),
        )
        .await
        .expect("seed recovery approval");
        let execution_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_recovery_execution_outbox(
                   company_id,proposal_task_id,failed_task_id,action,approval_event_seq
               ) VALUES($1,$2,$3,'retry',$4) RETURNING id"#,
        )
        .bind(company_id)
        .bind(proposal_task_id)
        .bind(failed_task_id)
        .bind(approval.seq)
        .fetch_one(pool)
        .await
        .expect("seed recovery execution");
        (company_id, proposal_task_id, execution_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn recovery_execution_reads_are_bounded_stable_and_tenant_scoped(pool: PgPool) {
        let (company_id, proposal_task_id, execution_id) =
            seed_pending_recovery_execution(&pool, "recovery-read-owner").await;
        let (other_company_id, _, other_execution_id) =
            seed_pending_recovery_execution(&pool, "recovery-read-other").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-recovery-read"),
            Some(pool),
        );

        let page = list_recovery_executions(
            State(state.clone()),
            Path(company_id),
            Query(ListRecoveryExecutionsQuery {
                status: Some("pending".into()),
                proposal_task_id: Some(proposal_task_id),
                limit: Some(1),
                offset: Some(0),
            }),
        )
        .await
        .expect("owner recovery page")
        .0;
        assert_eq!(page["company_id"], company_id.to_string());
        assert_eq!(page["executions"].as_array().map(Vec::len), Some(1));
        assert_eq!(page["executions"][0]["id"], execution_id.to_string());
        assert_eq!(page["executions"][0]["status"], "pending");
        assert_eq!(page["executions"][0]["attempt_count"], 0);

        let foreign_page = list_recovery_executions(
            State(state),
            Path(other_company_id),
            Query(ListRecoveryExecutionsQuery {
                status: None,
                proposal_task_id: Some(proposal_task_id),
                limit: Some(10),
                offset: Some(0),
            }),
        )
        .await
        .expect("foreign filter is an empty page")
        .0;
        assert_eq!(foreign_page["executions"].as_array().map(Vec::len), Some(0));
        assert_ne!(execution_id, other_execution_id);
    }
    // ── Org-chart bounded assignment ────────────────────────────────────────

    /// exec -> cos -> mgr -> builder, plus a sibling branch cos -> other_mgr.
    /// Returns the company and the agent names, already wired into the chart.
    async fn assignment_chart(pool: &PgPool, slug: &str) -> Uuid {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let mut last: Option<Uuid> = None;
        let mut cos = None;
        for (name, role, chain) in [
            ("exec", "owner", true),
            ("cos", "Chief of Staff", true),
            ("mgr", "Engineering Lead", true),
            ("builder", "worker", true),
        ] {
            let id = sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO company_agents(company_id,name,role,status,reports_to) \
                 VALUES($1,$2,$3,'active',$4) RETURNING id",
            )
            .bind(company_id)
            .bind(name)
            .bind(role)
            .bind(if chain { last } else { None })
            .fetch_one(pool)
            .await
            .unwrap();
            if name == "cos" {
                cos = Some(id);
            }
            last = Some(id);
        }
        // Sibling branch, so "sideways" is a real direction and not just "unrelated".
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status,reports_to) \
             VALUES($1,'other-mgr','Research Lead','active',$2)",
        )
        .bind(company_id)
        .bind(cos.unwrap())
        .execute(pool)
        .await
        .unwrap();
        company_id
    }

    async fn may_direct(pool: &PgPool, company_id: Uuid, actor: &str, target: &str) -> bool {
        let mut tx = pool.begin().await.unwrap();
        let verdict = enforce_assignment_within_subtree_tx(
            &mut tx,
            company_id,
            actor,
            Some(target),
            "owner_persona",
        )
        .await
        .is_ok();
        tx.rollback().await.unwrap();
        verdict
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn work_travels_down_the_chart_but_never_up_or_sideways(pool: PgPool) {
        let company_id = assignment_chart(&pool, "assign-direction").await;

        // Down, at one hop and at several.
        assert!(may_direct(&pool, company_id, "mgr", "builder").await);
        assert!(may_direct(&pool, company_id, "cos", "builder").await);
        assert!(may_direct(&pool, company_id, "exec", "builder").await);
        // At yourself.
        assert!(may_direct(&pool, company_id, "builder", "builder").await);

        // Up — the defect this whole change set exists to close.
        assert!(
            !may_direct(&pool, company_id, "builder", "mgr").await,
            "a builder must not be able to put work on its own manager"
        );
        assert!(!may_direct(&pool, company_id, "mgr", "exec").await);

        // Sideways, into a sibling branch under the same CoS.
        assert!(!may_direct(&pool, company_id, "mgr", "other-mgr").await);

        // An actor that is not in the chart at all keeps its old behaviour: it is
        // bounded by delegation scope, not by a subtree it does not occupy.
        assert!(may_direct(&pool, company_id, "some-runtime-binding", "builder").await);
        assert!(may_direct(&pool, company_id, "mgr", "not-an-agent").await);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn create_task_refuses_an_owner_persona_above_the_caller(pool: PgPool) {
        // Proves the guard is actually wired into the handler, not merely present.
        let company_id = assignment_chart(&pool, "assign-create-task").await;
        let token = "hsmp_assignment_builder_token";
        let builder_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND name='builder'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_principal_tokens \
               (company_id,principal,token_hash,created_by,principal_kind,principal_id) \
             VALUES ($1,'builder',$2,'exec','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(token))
        .bind(builder_id)
        .execute(&pool)
        .await
        .unwrap();

        // Give the builder real, unimpeachable task authority — a root grant from the
        // company owner. This is the point of the test: delegation scope and position
        // in the chart are orthogonal. Holding `company_os:tasks` says the builder may
        // mutate tasks; it says nothing about whom it may put them on. Without this the
        // request dies at the delegation gate and never reaches the subtree check,
        // which would make the test pass for the wrong reason.
        let exec_id: Uuid =
            sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='exec'")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO company_delegations \
               (company_id,grantor,grantee,action_scope,status,expires_at, \
                grantor_kind,grantor_id,grantee_kind,grantee_id) \
             VALUES ($1,'exec','builder',$2,'active', now() + interval '7 days', \
                     'company_agent',$3,'company_agent',$4)",
        )
        .bind(company_id)
        .bind(TASK_MUTATION_SCOPE)
        .bind(exec_id)
        .bind(builder_id)
        .execute(&pool)
        .await
        .unwrap();

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-assignment-direction"),
            Some(pool.clone()),
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );

        let upward: CreateTaskBody = serde_json::from_value(json!({
            "title": "work for my manager",
            "actor": "builder",
            "owner_persona": "mgr",
        }))
        .unwrap();
        let refusal = create_task(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(upward),
        )
        .await
        .expect_err("a builder must not open a task owned by its manager");
        assert_eq!(refusal.0, StatusCode::FORBIDDEN, "body: {}", refusal.1 .0);
        assert_eq!(refusal.1 .0["field"], "owner_persona", "body: {}", refusal.1 .0);

        let downward: CreateTaskBody = serde_json::from_value(json!({
            "title": "work for myself",
            "actor": "builder",
            "owner_persona": "builder",
        }))
        .unwrap();
        create_task(State(state), Path(company_id), headers, Json(downward))
            .await
            .expect("but it may still own its own work");
    }

}
