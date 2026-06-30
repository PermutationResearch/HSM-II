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
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::security::validate_outbound_url;

use super::agents;
use super::flat_intake::{
    append_flat_bead_capability_refs, flat_intake_artifacts, TaskEnvelopeInput,
};
use super::http_api::{emit_task_event, enforce_runtime_budget_stop, register_idempotency};
use super::http_goals::compute_goal_ancestry;
use super::http_governance::normalize_decision;
use super::no_db;
use super::reputation::{query_reputation, record_reputation_event};
use super::separate_verifier;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks",
            get(list_tasks).post(create_task),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id",
            delete(delete_task),
        )
        .route("/api/company/tasks/:task_id/state", patch(patch_task_state))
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
        .route("/api/company/tasks/:task_id/release", post(release_task))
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
    pub(crate) run_status: String,
    pub(crate) tool_calls: i32,
    pub(crate) log_tail: String,
    pub(crate) finished_at: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) updated_at: chrono::DateTime<chrono::Utc>,
}

async fn upsert_run_snapshot_running(
    pool: &PgPool,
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
    .execute(pool)
    .await?;
    Ok(())
}

/// On checkout release: mark a still-`running` snapshot as success without clobbering `error` / `idle`.
async fn finalize_run_snapshot_on_release(pool: &PgPool, task_id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE task_run_snapshots
           SET run_status = CASE WHEN run_status = 'running' THEN 'success' ELSE run_status END,
               finished_at = CASE
                   WHEN run_status = 'running' AND finished_at IS NULL THEN NOW()
                   ELSE finished_at
               END,
               updated_at = NOW()
           WHERE task_id = $1"#,
    )
    .bind(task_id)
    .execute(pool)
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
    Json(body): Json<PostStigmergicNoteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let text = body.text.trim();
    if text.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "text required" })),
        ));
    }
    let actor = body.actor.trim();
    let actor = if actor.is_empty() {
        "operator".to_string()
    } else {
        actor.to_string()
    };

    let row =
        sqlx::query_as::<_, (SqlxJson<Value>,)>("SELECT context_notes FROM tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(pool)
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
    note_obj.insert("text".into(), json!(text));
    if let Some(m) = body.meta {
        note_obj.insert("meta".into(), m);
    }
    arr.push(Value::Object(note_obj));
    if arr.len() > MAX_STIGMERGIC_NOTES {
        let drop = arr.len() - MAX_STIGMERGIC_NOTES;
        arr = arr.split_off(drop);
    }
    let new_notes = Value::Array(arr);

    sqlx::query("UPDATE tasks SET context_notes = $2, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .bind(SqlxJson(new_notes.clone()))
        .execute(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    // Emit task event for the note — need company_id
    if let Ok(Some(cid)) =
        sqlx::query_scalar::<_, Uuid>("SELECT company_id FROM tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(pool)
            .await
    {
        emit_task_event(
            pool,
            task_id,
            cid,
            "stigmergic_note",
            &actor,
            json!({ "note": text }),
        )
        .await;
    }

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

/// Task-local continual-harness overlay: append or clear reversible `context_notes`
/// surfaced under **Task-local harness overlay** in `llm-context`.
async fn post_task_harness_overlay(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<PostHarnessOverlayBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let row = sqlx::query_as::<_, (SqlxJson<Value>, Uuid)>(
        "SELECT context_notes, company_id FROM tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_optional(pool)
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
        let text = ap.text.trim();
        if text.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "apply.text required" })),
            ));
        }
        let mut meta = ap.meta.unwrap_or_else(|| json!({}));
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
        super::promotion_gates::validate_ship_artifact_meta(&meta)?;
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

    let new_notes = Value::Array(arr.clone());

    sqlx::query("UPDATE tasks SET context_notes = $2, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .bind(SqlxJson(new_notes.clone()))
        .execute(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let action = if body.clear {
        "harness_overlay_cleared"
    } else {
        "harness_overlay_applied"
    };
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'continual_harness', $2, 'task', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "clear": body.clear,
        "overlay_filter": body.overlay_id,
    })))
    .execute(pool)
    .await;

    emit_task_event(
        pool,
        task_id,
        company_id,
        action,
        "continual_harness",
        json!({ "context_notes_len": arr.len() }),
    )
    .await;

    Ok(Json(json!({ "ok": true, "context_notes": new_notes })))
}

async fn list_tasks(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, TaskRow>(
        r#"SELECT id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                  owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text
           FROM tasks WHERE company_id = $1 ORDER BY priority DESC, created_at"#,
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
    let snaps = sqlx::query_as::<_, TaskRunSnapRow>(
        r#"SELECT task_id, run_status, tool_calls, log_tail, finished_at, updated_at
           FROM task_run_snapshots WHERE company_id = $1"#,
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
                        "log_tail": s.log_tail,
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
    Ok(Json(json!({ "tasks": tasks })))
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
    /// Pre-assign to a specific agent persona slug. Validated against company_agents roster.
    #[serde(default)]
    checked_out_by: Option<String>,
    #[serde(default)]
    parent_task_id: Option<Uuid>,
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
        .map(Value::String)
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
    Json(body): Json<CreateTaskBody>,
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
            source: body.source.clone(),
            source_ref: body.source_ref.clone(),
            intent: body.intent.clone().or_else(|| Some(title.clone())),
            priority: body.priority,
            project_hint: body
                .project_hint
                .clone()
                .or_else(|| project_uuid.map(|id| id.to_string())),
            customer_hint: body.customer_hint.clone(),
            evidence_refs: body
                .evidence_refs
                .clone()
                .unwrap_or_else(|| body.workspace_attachment_paths.clone().unwrap_or_default()),
            dedupe_keys: body.dedupe_keys.clone().unwrap_or_default(),
            tags: body.tags.clone().unwrap_or_default(),
        },
        &[],
    );
    let flat_refs = append_flat_bead_capability_refs(body.capability_refs.clone(), &flat_intake);
    let caps_json = normalize_capability_refs(Some(flat_refs))
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let priority_val = body.priority.unwrap_or(0).clamp(-1000, 1000);

    // Validate checked_out_by against the agent roster
    let checked_out_by_val = if let Some(ref slug) = body.checked_out_by {
        let slug = slug.trim();
        if !slug.is_empty() {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active')",
            )
            .bind(company_id)
            .bind(slug)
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
            Some(slug.to_string())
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
    .bind(&body.specification)
    .bind(SqlxJson(ws_json))
    .bind(SqlxJson(caps_json))
    .bind(&body.owner_persona)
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
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let actor = row
        .owner_persona
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("company_os");
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'task_created', 'task', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(row.id.to_string())
    .bind(SqlxJson(json!({
        "title": row.title,
        "owner_persona": row.owner_persona,
        "primary_goal_id": row.primary_goal_id,
        "parent_task_id": row.parent_task_id,
        "display_number": row.display_number,
        "capability_refs": row.capability_refs.0,
        "flat_intake": flat_intake.clone(),
    })))
    .execute(pool)
    .await;

    emit_task_event(
        pool,
        row.id,
        company_id,
        "created",
        actor,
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
    Json(body): Json<PatchTaskSlaBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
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
    .bind(body.sla_policy.as_ref())
    .bind(body.escalate_after)
    .bind(body.status_reason.as_ref())
    .bind(body.priority)
    .fetch_optional(pool)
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
    Ok(Json(json!({ "task": task })))
}

#[derive(Deserialize, Default)]
struct PatchTaskContextBody {
    #[serde(default)]
    specification: Option<String>,
    #[serde(default)]
    workspace_attachment_paths: Option<Vec<String>>,
    #[serde(default)]
    capability_refs: Option<Vec<Value>>,
}

async fn patch_task_context(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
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
        Some(SqlxJson(
            normalize_capability_refs(Some(c.clone()))
                .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?,
        ))
    } else {
        None
    };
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
    .bind(body.specification.as_deref())
    .bind(ws_bind)
    .bind(caps_bind)
    .fetch_optional(pool)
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
    if body.capability_refs.is_some() {
        let _ = sqlx::query(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, 'task_context_patch', 'task_capability_refs_updated', 'task', $2, $3, 'info')"#,
        )
        .bind(task.company_id)
        .bind(task_id.to_string())
        .bind(SqlxJson(json!({ "capability_refs": task.capability_refs.0 })))
        .execute(pool)
        .await;
    }
    Ok(Json(json!({ "task": task })))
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
    let next_state = match decision {
        "blocked" => "blocked",
        "admin_required" => "waiting_admin",
        _ => "in_progress",
    };
    let reason = body.reason.trim();
    let status_reason = if reason.is_empty() {
        format!("policy:{decision}")
    } else {
        format!("policy:{decision}:{reason}")
    };

    let task = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            state = $2,
            status_reason = $3,
            requires_human = CASE WHEN $2 = 'in_progress' THEN FALSE ELSE requires_human END,
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(next_state)
    .bind(status_reason.clone())
    .fetch_optional(pool)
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
    if let Some(k) = headers
        .get("Idempotency-Key")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let payload = json!({
            "task_id": task_id,
            "decision_mode": decision,
            "reason": reason,
        });
        let ok = register_idempotency(pool, task.company_id, "task_decision", k, &payload)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?;
        if !ok {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"duplicate idempotency key"})),
            ));
        }
    }

    let actor = if body.actor.trim().is_empty() {
        "admin"
    } else {
        body.actor.trim()
    };
    let _ = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, decision, severity)
           VALUES ($1, $2, 'task_policy_decision', 'task', $3, $4, $5, $6)"#,
    )
    .bind(task.company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(
        json!({ "decision_mode": decision, "reason": reason }),
    ))
    .bind(decision)
    .bind(if decision == "blocked" {
        "warn"
    } else {
        "info"
    })
    .execute(pool)
    .await;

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
    Json(body): Json<PostRequiresHumanBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut reason = body.reason.trim().to_string();
    let mut requires_human = body.requires_human;
    let reputation_query = format!(
        "task_requires_human:{} actor:{} reason:{}",
        task_id,
        body.actor.trim(),
        reason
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
    .fetch_optional(pool)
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
    record_reputation_event(
        Some(pool),
        Some(task.company_id),
        Some(task.id),
        None,
        Some(body.actor.trim()).filter(|s| !s.is_empty()),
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
    let actor = if body.actor.trim().is_empty() {
        "agent"
    } else {
        body.actor.trim()
    };
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'task_requires_human', 'task', $3, $4, 'info')"#,
    )
    .bind(task.company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "requires_human": requires_human,
        "reason": reason,
        "reputation_score": reputation_score.clone(),
    })))
    .execute(pool)
    .await;

    // Emit task event
    emit_task_event(
        pool,
        task_id,
        task.company_id,
        "requires_human",
        actor,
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
    Json(body): Json<CheckoutBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let agent = body.agent_ref.trim().to_string();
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
    enforce_runtime_budget_stop(pool, company_id, &agent).await?;
    let ttl_sec = body.ttl_sec.clamp(60, 86_400);
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            checked_out_by = $1,
            checked_out_until = NOW() + ($2::bigint * INTERVAL '1 second'),
            state = CASE WHEN state = 'open' THEN 'in_progress' ELSE state END,
            updated_at = NOW()
           WHERE id = $3
             AND (
               checked_out_by IS NULL
               OR checked_out_until < NOW()
               OR lower(trim(checked_out_by)) = lower($1)
             )
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(&agent)
    .bind(ttl_sec)
    .bind(task_id)
    .fetch_optional(pool)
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
    });
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'task_checkout_agent_profile', 'task', $3, $4, 'info')"#,
    )
    .bind(t.company_id)
    .bind(&agent)
    .bind(task_id.to_string())
    .bind(SqlxJson(gov_payload))
    .execute(pool)
    .await;

    let _ = upsert_run_snapshot_running(pool, t.company_id, task_id).await;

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
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let deleted = sqlx::query_scalar::<_, bool>(
        "DELETE FROM tasks WHERE id = $1 AND company_id = $2 RETURNING TRUE",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if deleted.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }
    Ok(Json(json!({ "deleted": true })))
}

#[derive(serde::Deserialize)]
struct PatchTaskStateBody {
    state: String,
    #[serde(default)]
    actor: String,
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
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET state = $2, updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification,
                     workspace_attachment_paths, capability_refs, state, owner_persona, parent_task_id,
                     spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number,
                     requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(&state)
    .fetch_optional(pool)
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
    let actor_str = body.actor.trim();
    let actor_str = if actor_str.is_empty() {
        "operator"
    } else {
        actor_str
    };
    emit_task_event(
        pool,
        task_id,
        t.company_id,
        "state_change",
        actor_str,
        json!({ "to": state }),
    )
    .await;
    Ok(Json(json!({ "task": t })))
}

/// `PATCH /api/company/tasks/:task_id/blocker` — set or clear `blocked_by_task_id`.
async fn patch_task_blocker(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<PatchTaskBlockerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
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
    .fetch_optional(pool)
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
    let actor_str = body.actor.trim();
    let actor_str = if actor_str.is_empty() {
        "operator"
    } else {
        actor_str
    };
    emit_task_event(
        pool,
        task_id,
        t.company_id,
        "blocker_update",
        actor_str,
        json!({ "blocked_by_task_id": body.blocked_by_task_id }),
    )
    .await;
    Ok(Json(json!({ "task": t })))
}

pub(crate) async fn release_task(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<ReleaseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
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
    .fetch_optional(pool)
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
    let actor = if body.actor.trim().is_empty() {
        "console"
    } else {
        body.actor.trim()
    };
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload)
           VALUES ($1, $2, 'release_checkout', 'task', $3, $4)"#,
    )
    .bind(t.company_id)
      .bind(actor)
      .bind(task_id.to_string())
      .bind(SqlxJson(json!({ "via": "release_task" })))
      .execute(pool)
      .await;

    let _ = finalize_run_snapshot_on_release(pool, task_id).await;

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
    Ok(Json(json!({ "rules": rows })))
}

async fn create_spawn_rule(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<CreateSpawnRuleBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let persona = body.subagent_persona.trim().to_string();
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
    let row = sqlx::query_as::<_, SpawnRuleRow>(
        r#"INSERT INTO task_spawn_rules
           (company_id, trigger_state, title_pattern, owner_persona, max_subtasks, subagent_persona, handoff_contract, review_contract, active)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,true)
           RETURNING id, company_id, trigger_state, title_pattern, owner_persona, max_subtasks, subagent_persona,
                     handoff_contract, review_contract, active, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.trigger_state.trim().to_ascii_lowercase())
    .bind(body.title_pattern.as_ref())
    .bind(body.owner_persona.as_ref())
    .bind(body.max_subtasks)
    .bind(persona)
    .bind(SqlxJson(body.handoff_contract))
    .bind(SqlxJson(body.review_contract))
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "rule": row }))))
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
    let parent = sqlx::query_as::<_, TaskRow>(
        r#"SELECT id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona,
                  parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text
           FROM tasks WHERE id = $1 AND company_id = $2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    let Some(parent) = parent else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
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
        let ok = register_idempotency(
            pool,
            company_id,
            "spawn_subagents",
            k,
            &json!({ "task_id": task_id }),
        )
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;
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
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    let actor = if body.actor.trim().is_empty() {
        "spawn_engine"
    } else {
        body.actor.trim()
    };
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1,$2,'task_spawn_subagents','task',$3,$4,'info')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({ "spawned_count": created.len() })))
    .execute(pool)
    .await;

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
    Ok(Json(json!({ "handoffs": rows })))
}

async fn post_task_handoff(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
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
    let row = sqlx::query_as::<_, TaskHandoffRow>(
        r#"INSERT INTO task_handoffs
           (company_id, task_id, from_agent, to_agent, handoff_contract, review_contract, status, notes)
           VALUES ($1,$2,$3,$4,$5,$6,'pending_review',$7)
           RETURNING id, company_id, task_id, from_agent, to_agent, handoff_contract, review_contract, status, notes,
                     created_at::text, reviewed_at, reviewed_by"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(body.from_agent.trim())
    .bind(body.to_agent.trim())
    .bind(SqlxJson(body.handoff_contract))
    .bind(SqlxJson(body.review_contract))
    .bind(body.notes.trim())
    .fetch_one(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    Ok((StatusCode::CREATED, Json(json!({ "handoff": row }))))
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

async fn audit_security_action(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, $3, $4, $5, $6, 'high')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(payload))
    .execute(pool)
    .await;
}

async fn apply_handoff_review(
    pool: &PgPool,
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
    .fetch_optional(pool)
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
    .bind(notes.trim())
    .bind(expected_company_id)
    .fetch_optional(pool)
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
    let exists: Option<(Uuid, Uuid)> =
        sqlx::query_as("SELECT id, company_id FROM task_handoffs WHERE id = $1")
            .bind(handoff_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": e.to_string()})),
                )
            })?;
    let Some((_hid, company_id)) = exists else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"handoff not found"})),
        ));
    };
    let mins = body.expires_minutes.unwrap_or(30).clamp(1, 240);
    let payload = HandoffActionTokenPayload {
        handoff_id,
        company_id,
        reviewer: body.reviewer.trim().to_string(),
        exp: (Utc::now() + chrono::Duration::minutes(mins)).timestamp(),
        nonce: Uuid::new_v4().to_string(),
    };
    let accept_signature = sign_handoff_action(&secret, &payload, "accept")
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;
    let reject_signature = sign_handoff_action(&secret, &payload, "reject")
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))))?;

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
    let claimed: Option<bool> = sqlx::query_scalar(
        r#"INSERT INTO handoff_action_nonces (nonce, handoff_id, company_id, used_at)
           VALUES ($1, $2, $3, NOW())
           ON CONFLICT (nonce) DO NOTHING
           RETURNING true"#,
    )
    .bind(body.payload.nonce.trim())
    .bind(body.payload.handoff_id)
    .bind(body.payload.company_id)
    .fetch_optional(pool)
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
        pool,
        body.payload.handoff_id,
        Some(body.payload.company_id),
        &decision,
        &body.payload.reviewer,
        &body.notes,
    )
    .await?;
    audit_security_action(
        pool,
        row.company_id,
        &body.payload.reviewer,
        "handoff_review_verified",
        "task_handoff",
        &row.id.to_string(),
        json!({
            "decision": decision,
            "verified": true,
            "task_id": row.task_id,
        }),
    )
    .await;
    Ok(Json(json!({ "handoff": row, "verified": true })))
}

async fn review_task_handoff(
    State(st): State<ConsoleState>,
    Path(handoff_id): Path<Uuid>,
    Json(body): Json<ReviewTaskHandoffBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let decision = body.decision.trim().to_ascii_lowercase();
    let h = apply_handoff_review(
        pool,
        handoff_id,
        None,
        &decision,
        &body.reviewer,
        &body.notes,
    )
    .await?;
    audit_security_action(
        pool,
        h.company_id,
        body.reviewer.trim(),
        "handoff_review",
        "task_handoff",
        &h.id.to_string(),
        json!({
            "decision": decision,
            "verified": false,
            "task_id": h.task_id,
        }),
    )
    .await;
    Ok(Json(json!({ "handoff": h })))
}
