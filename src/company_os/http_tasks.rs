//! Task CRUD, queue, checkout, spawn, and handoff HTTP handlers.

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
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

use super::adoption_packets::{ContextPacket, EvidencePacket, PacketPersistenceError};
use super::agents;
use super::flat_intake::{
    append_flat_bead_capability_refs, flat_intake_artifacts, TaskEnvelopeInput,
};
use super::http_api::{emit_task_event, enforce_runtime_budget_stop};
use super::http_goals::compute_goal_ancestry_tx;
use super::http_governance::normalize_decision;
use super::no_db;
use super::reputation_v1::{query, record_event, ReputationSubject};
use super::run_status::RunStatus;
use super::separate_verifier;
use super::work_package_governance::{
    delegation_enforced_tx, governance_context_tx, hash_principal_token, redact_secret_text,
    redact_text, redact_value, resolve_principal_tx, with_governance, PRINCIPAL_TOKEN_HEADER,
};

mod terminal_break_glass;
use terminal_break_glass::post_task_terminal_break_glass;
#[cfg(test)]
use terminal_break_glass::TerminalBreakGlassBody;

const TASK_MUTATION_SCOPE: &str = "company_os:tasks";
const TASK_ASSIGNMENT_SCOPE: &str = "company_os:assignments";
pub(crate) type ApiError = (StatusCode, Json<Value>);

fn task_db_err(error: sqlx::Error) -> ApiError {
    // A replayed request-level `Idempotency-Key` collides on the authority
    // ledger before any route reaches its own `request_idempotency` claim.
    // Shared with every other governed path so the predicate cannot drift.
    if let Some(conflict) = super::work_package_governance::duplicate_command_conflict(&error) {
        return conflict;
    }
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
    task_authority_guard_tx(tx, company_id, headers, claimed_actor, default_actor, true).await
}

async fn task_authority_guard_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
    default_actor: &str,
    record_token_usage: bool,
) -> Result<(String, Value), ApiError> {
    // Install the request envelope before any task projection write.  The
    // immutable task ledgers copy these transaction-local settings in their
    // BEFORE/AFTER triggers. Identity is minted when the client did not send
    // it; only the retry key stays optional.
    super::event_provenance::install_from_headers_tx(tx, headers).await?;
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
    let (actor, auth) = if record_token_usage {
        resolve_principal_tx(tx, company_id, headers, claimed_actor, default_actor).await?
    } else {
        super::work_package_governance::resolve_principal_read_only_tx(
            tx,
            company_id,
            headers,
            claimed_actor,
            default_actor,
        )
        .await?
    };
    let governance =
        governance_context_tx(tx, company_id, &actor, TASK_MUTATION_SCOPE, auth.as_ref())
            .await
            .map_err(task_db_err)?;
    let unscoped = governance
        .pointer("/delegation/mode")
        .and_then(Value::as_str)
        == Some("unscoped_bearer");
    let token_id = (governance.get("auth_mode").and_then(Value::as_str) == Some("principal_token")
        && governance
            .get("authenticated_principal")
            .and_then(Value::as_str)
            == Some(actor.as_str()))
    .then(|| {
        governance
            .get("principal_token_id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
    })
    .flatten();
    let is_owner_or_admin = if let Some(token_id) = token_id {
        super::http_ops::principal_holds_owner_authority_tx(tx, company_id, token_id, &actor)
            .await
            .map_err(task_db_err)?
    } else {
        false
    };
    if delegation_enforced_tx(tx, company_id)
        .await
        .map_err(task_db_err)?
        && unscoped
        && !is_owner_or_admin
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"delegation required","scope":TASK_MUTATION_SCOPE})),
        ));
    }
    Ok((actor, governance))
}

/// Require a separate authority grant before changing who owns work.
///
/// `company_os:tasks` permits bounded task operations; it must not also make
/// every task worker an organization-wide dispatcher. Authenticated active
/// owners/admins are the authority root and may assign directly. Everyone
/// else needs a live `company_os:assignments` delegation in addition to the
/// ordinary task grant. The delegation lookup locks its full ancestry, so a
/// concurrent revocation cannot race an assignment write.
async fn assignment_mutation_guard_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    task_governance: &Value,
) -> Result<(), ApiError> {
    // Governance comes from the preceding token revalidation in this transaction.
    // Require the authenticated actor binding before consulting root authority.
    let token_id = (task_governance.get("auth_mode").and_then(Value::as_str)
        == Some("principal_token")
        && task_governance
            .get("authenticated_principal")
            .and_then(Value::as_str)
            == Some(actor))
    .then(|| {
        task_governance
            .get("principal_token_id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
    })
    .flatten();
    let is_owner_or_admin = if let Some(token_id) = token_id {
        super::http_ops::principal_holds_owner_authority_tx(tx, company_id, token_id, actor)
            .await
            .map_err(task_db_err)?
    } else {
        false
    };
    if is_owner_or_admin {
        return Ok(());
    }

    let assignment_governance =
        governance_context_tx(tx, company_id, actor, TASK_ASSIGNMENT_SCOPE, None)
            .await
            .map_err(task_db_err)?;
    let unscoped = assignment_governance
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
            Json(json!({
                "error":"assignment delegation required",
                "scope":TASK_ASSIGNMENT_SCOPE,
            })),
        ));
    }
    Ok(())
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
/// A device-issued `zeron-desktop-*` worker holding a live owner/admin-rooted
/// `company_os:assignments` delegation is treated like the first hole: it acts for a
/// human who is not in the chart (`company_desktop_agent_assignment_root_is_live`).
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
    let allowed: Option<bool> = sqlx::query_scalar(
        r#"SELECT bool_and(company_agent_can_direct($1, actor.id, target.id))
             FROM company_agents actor
             JOIN company_agents target
               ON target.company_id = actor.company_id
              AND (target.name = $3 OR target.id::text = $3)
            WHERE actor.company_id = $1 AND actor.name = $2
              AND NOT company_desktop_agent_assignment_root_is_live($1, actor.id)"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(target)
    .fetch_one(&mut **tx)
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
/// States a model-backed worker may set on a task it created itself, and the
/// states it may move one from (owner decision, 2026-10-15). Direct
/// `in_progress` stays with checkout; `closed` and `waiting_admin`, reopening
/// a finished task, and anything a person must decide stay human.
const AGENT_OWN_TASK_TARGET_STATES: [&str; 4] = ["open", "blocked", "done", "cancelled"];
const AGENT_OWN_TASK_SOURCE_STATES: [&str; 3] = ["open", "blocked", "in_progress"];

/// The database-free part of the agent own-task rule.
fn agent_own_task_transition_allowed(
    current_state: &str,
    next_state: &str,
    requires_human: bool,
    status_reason: Option<&str>,
) -> bool {
    !requires_human
        && !status_reason.is_some_and(|reason| reason.starts_with("channel_decision_request:"))
        && current_state != next_state
        && AGENT_OWN_TASK_SOURCE_STATES.contains(&current_state)
        && AGENT_OWN_TASK_TARGET_STATES.contains(&next_state)
}

/// The owner-approved exception to human-only task state authority: an
/// active model-backed worker, authenticated by its own principal token and
/// holding a live `company_os:tasks` delegation, may move a task it created
/// itself (per the append-only `task_created` receipt, never request input)
/// within `agent_own_task_transition_allowed`. Everything else keeps
/// `require_human_task_authority_tx`.
async fn agent_own_task_state_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    governance: &Value,
    next_state: &str,
) -> Result<bool, ApiError> {
    let delegated_tasks_principal = governance.get("auth_mode").and_then(Value::as_str)
        == Some("principal_token")
        && governance
            .get("authenticated_principal")
            .and_then(Value::as_str)
            == Some(actor)
        && governance
            .pointer("/delegation/mode")
            .and_then(Value::as_str)
            == Some("delegated")
        && governance
            .pointer("/delegation/action_scope")
            .and_then(Value::as_str)
            == Some(super::work_package_governance::SCOPE_TASKS);
    if !delegated_tasks_principal {
        return Ok(false);
    }
    let model_worker: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND adapter_type IS NOT NULL AND lower(role) NOT IN ('owner','admin'))",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)?;
    if !model_worker {
        return Ok(false);
    }
    let created_it: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='task_created' AND subject_type='task' AND subject_id=$2 AND actor=$3)",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)?;
    if !created_it {
        return Ok(false);
    }
    let (current_state, requires_human, status_reason): (String, bool, Option<String>) =
        sqlx::query_as(
            "SELECT state,requires_human,status_reason FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(task_db_err)?;
    Ok(agent_own_task_transition_allowed(
        &current_state,
        next_state,
        requires_human,
        status_reason.as_deref(),
    ))
}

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
    // A device-authorized human membership reaches this through the exact
    // human-approval decision route. Routes still admitted by task delegation
    // (state PATCH, `requires_human` release, break-glass) can only be held by
    // an operator principal: a human company agent (no model adapter) with an
    // owner/admin role, as before human memberships existed.
    if let Some(authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        tx, company_id, actor, governance,
    )
    .await
    .map_err(task_db_err)?
    {
        if super::agent_oversight::role_is_owner_or_admin(&authority.role) {
            return Ok(());
        }
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"active owner/admin human membership required for task authority"}),
            ),
        ));
    }
    let is_owner_or_admin_operator: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)?;
    if !is_owner_or_admin_operator {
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
) -> Result<Uuid, ApiError> {
    let origin = if matches!(
        governance.get("auth_mode").and_then(Value::as_str),
        Some("principal_token" | "internal_system")
    ) {
        "system"
    } else {
        "external"
    };
    let receipt_id = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,$4,$5,$6,'info',$7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(SqlxJson(with_governance(payload, governance)))
    .bind(origin)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)?;
    Ok(receipt_id)
}

pub(crate) async fn register_task_idempotency_tx(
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
            get(get_task).delete(delete_task),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/verify",
            get(verify_task),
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
        .route(
            "/api/company/tasks/:task_id/metadata",
            get(get_task_metadata),
        )
        .route("/api/company/tasks/:task_id/sla", patch(patch_task_sla))
        .route(
            "/api/company/tasks/:task_id/decision",
            post(post_task_decision),
        )
        .route(
            "/api/company/tasks/:task_id/channel-decision-request",
            post(post_channel_task_decision_request),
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
            "/api/company/tasks/:task_id/conversation",
            delete(delete_task_conversation),
        )
        .route(
            "/api/company/tasks/:task_id/harness-overlay",
            post(post_task_harness_overlay),
        )
        .route(
            "/api/company/tasks/:task_id/context-packets",
            get(get_latest_context_packet).post(post_context_packet),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/context-projection.md",
            get(get_task_context_projection_markdown),
        )
        .route(
            "/api/company/tasks/:task_id/evidence-packets",
            post(post_evidence_packet),
        )
}

/// Render a task's current canonical rows as a Markdown review artifact.
///
/// The request is intentionally an authenticated, read-only tenant snapshot:
/// no Markdown or Git content is accepted, and generating the file cannot
/// create a task, memory, governance, or context-manifest write.
async fn get_task_context_projection_markdown(
    State(state): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut tx = begin_task_verification_read(&state, company_id, &headers).await?;
    let projection =
        super::context_projection::render_task_context_projection_tx(&mut tx, company_id, task_id)
            .await
            .map_err(task_db_err)?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"task not found for company"})),
                )
            })?;
    tx.commit().await.map_err(task_db_err)?;

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=CONTEXT_PACKET-{task_id}.md"),
        )
        .body(Body::from(projection.markdown))
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })
}

async fn post_context_packet(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(packet): Json<ContextPacket>,
) -> Result<Json<Value>, ApiError> {
    if packet.task_id != task_id {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"packet task_id must match route"})),
        ));
    }
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    if packet.company_id != company_id {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"packet company_id must match task tenant"})),
        ));
    }
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    let digest = packet.digest().map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid context packet","detail":error.to_string()})),
        )
    })?;
    let receipt_id = packet
        .persist_tx(&mut tx, &actor, governance)
        .await
        .map_err(|error| match error {
            PacketPersistenceError::Invalid(error) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"invalid context packet","detail":error.to_string()})),
            ),
            PacketPersistenceError::Database(error) => task_db_err(error),
        })?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(json!({
        "schema":"hsm.company_os.context_packet.accepted.v1",
        "packet":packet,
        "packet_digest":digest,
        "receipt_id":receipt_id,
    })))
}

async fn get_latest_context_packet(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    let row = sqlx::query_as::<_, (Uuid, SqlxJson<Value>)>(
        r#"SELECT id, payload FROM governance_events
           WHERE company_id=$1 AND action='context_packet.created'
             AND subject_type='task' AND subject_id=$2
           ORDER BY created_at DESC, id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(task_db_err)?;
    let Some((receipt_id, SqlxJson(payload))) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"context packet not found"})),
        ));
    };
    let packet: ContextPacket =
        serde_json::from_value(payload["packet"].clone()).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(
                    json!({"error":"stored context packet is invalid","detail":error.to_string()}),
                ),
            )
        })?;
    let markdown = packet.render_markdown().map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": "stored context packet cannot render",
                "detail": error.to_string()
            })),
        )
    })?;
    let read_receipt_id: Uuid = sqlx::query_scalar::<_, Uuid>(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, $2, 'context_packet.read', 'task', $3, $4, 'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "schema": "hsm.company_os.context_packet.read.v1",
        "packet_digest": payload["packet_digest"],
        "packet_receipt_id": receipt_id,
        "governance": governance,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(json!({
        "schema":"hsm.company_os.context_packet.read.v1",
        "packet":packet,
        "packet_digest":payload["packet_digest"],
        "markdown":markdown,
        "packet_receipt_id":receipt_id,
        "read_receipt_id":read_receipt_id,
    })))
}

async fn post_evidence_packet(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Json(packet): Json<EvidencePacket>,
) -> Result<Json<Value>, ApiError> {
    if packet.task_id != task_id {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"packet task_id must match route"})),
        ));
    }
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    if packet.company_id != company_id {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"packet company_id must match task tenant"})),
        ));
    }
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    let digest = packet.digest().map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid evidence packet","detail":error.to_string()})),
        )
    })?;
    let receipt_id = packet
        .persist_tx(&mut tx, &actor, governance)
        .await
        .map_err(|error| match error {
            PacketPersistenceError::Invalid(error) => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"invalid evidence packet","detail":error.to_string()})),
            ),
            PacketPersistenceError::Database(error) => task_db_err(error),
        })?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(json!({
        "schema":"hsm.company_os.evidence_packet.accepted.v1",
        "packet":packet,
        "packet_digest":digest,
        "receipt_id":receipt_id,
    })))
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
    /// Selected only by the create, get, and list queries; other queries
    /// leave it `None`. `None` is omitted from JSON, so an absent field means
    /// "type unknown" or "not loaded by this endpoint", never a real value.
    #[sqlx(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) task_type_key: Option<String>,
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

fn task_projection_terminal_run_statuses() -> Vec<&'static str> {
    [
        RunStatus::Idle,
        RunStatus::Running,
        RunStatus::Waiting,
        RunStatus::Deferred,
        RunStatus::SettlementPending,
        RunStatus::Success,
        RunStatus::Error,
        RunStatus::Cancelled,
    ]
    .into_iter()
    .filter(|status| status.is_finished())
    .map(RunStatus::as_str)
    .collect()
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

#[derive(Default, Deserialize)]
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
    // Harness overlays render into prompts outside the untrusted-note fence.
    // Only POST …/harness-overlay may write one; a generic note carrying the
    // overlay labels is refused rather than silently relabelled.
    if note_claims_harness_overlay(&actor, body.meta.as_ref()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "harness overlays are written only through the harness-overlay route",
                "code": "note_overlay_label_reserved",
            })),
        ));
    }

    // Typed evidence classes (hsm-doctrine-evidence-classes-0act): a note that
    // declares `meta.verification` is validated and stamped before it can
    // count as evidence; a refusal is receipted, never a silent accept.
    let mut meta = body.meta;
    if let Some(meta_val) = meta.as_mut() {
        if super::task_evidence::meta_declares_verification(meta_val) {
            let hsmii_home: Option<String> =
                sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
                    .bind(company_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(task_db_err)?;
            let workspace = hsmii_home
                .as_deref()
                .map(str::trim)
                .filter(|home| !home.is_empty())
                .map(std::path::Path::new);
            if let Err(refusal) =
                super::task_evidence::validate_evidence_meta(meta_val, workspace).await
            {
                // Receipt via the pool after the tx is gone: a rolled-back tx
                // would swallow the refusal event (hsm-refusal-receipts-g3ki).
                let _ = tx.rollback().await;
                emit_task_event(
                    pool,
                    task_id,
                    company_id,
                    "evidence_refused",
                    &actor,
                    json!({
                        "schema": "hsm.company_os.evidence_refusal.v1",
                        "code": refusal.code,
                        "detail": refusal.detail,
                        "phase": "note_admission",
                    }),
                )
                .await;
                return Err((
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({ "error": refusal.detail, "code": refusal.code })),
                ));
            }
        }
    }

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
    if let Some(m) = meta {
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

    let receipt_id = task_mutation_receipt_tx(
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

    Ok(Json(json!({
        "ok": true,
        "context_notes": new_notes,
        "receipt_id": receipt_id,
    })))
}

/// Delete one AgentChat conversation at task grain: every stigmergic note on
/// the task (`context_notes`) and every company-memory entry the chat wrote
/// for it (compaction summaries and any raw-turn archive tagged `task:<id>`).
/// One transaction, one task receipt, and the memory ledger records each
/// entry's `memory_entry_deleted.v1` event through its own triggers. The task
/// itself, its events, and its runs are not touched: those are the
/// governance record, not the conversation.
async fn delete_task_conversation(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, "", "operator").await?;
    // The purge also mutates company memory, so hold that scope's authority
    // lock too, after the task lock, before touching memory rows.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;

    let row =
        sqlx::query_as::<_, (SqlxJson<Value>,)>("SELECT context_notes FROM tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(task_db_err)?;
    let Some((SqlxJson(notes_val_raw),)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    let notes_removed = match notes_val_raw {
        Value::Array(notes) => notes.len(),
        _ => 0,
    };

    let task_tag = format!("task:{task_id}");
    // A conversation memory that is one side of an unresolved contradiction
    // would take the contradiction with it; a human owner or admin resolves
    // the pair first, as for any other memory delete.
    let conversation_memory_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_memory_entries
           WHERE company_id = $1
             AND source IN ('agent_chat_compaction', 'agent_chat_conversation')
             AND $2 = ANY(tags)
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(&task_tag)
    .fetch_all(&mut *tx)
    .await
    .map_err(task_db_err)?;
    let contested = super::memory_arbitrator::unresolved_contradictions(
        &mut *tx,
        company_id,
        &conversation_memory_ids,
    )
    .await
    .map_err(task_db_err)?;
    if !contested.is_empty() {
        let refusal = json!({
            "error": "this conversation's memory has an unresolved contradiction",
            "reason_code": "memory_contradiction_unresolved",
            "contested": contested,
            "detail": "a human owner or admin resolves it through memory-contradictions/resolve before the conversation is deleted",
        });
        let _ = tx.rollback().await;
        // Refusal evidence is outside the rolled-back transaction.
        if let Err(error) = sqlx::query(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
             VALUES($1,$2,'task_conversation_delete_refused','task',$3,$4,'warning','system')",
        )
        .bind(company_id)
        .bind(&actor)
        .bind(task_id.to_string())
        .bind(json!({"refusal": refusal, "governance": governance}))
        .execute(pool)
        .await
        {
            tracing::warn!(%company_id, %task_id, %error, "conversation delete refusal receipt failed");
        }
        return Err((StatusCode::CONFLICT, Json(refusal)));
    }

    sqlx::query("UPDATE tasks SET context_notes = '[]'::jsonb, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .map_err(task_db_err)?;

    let memory_ids: Vec<Uuid> = sqlx::query_scalar(
        r#"DELETE FROM company_memory_entries
           WHERE company_id = $1
             AND source IN ('agent_chat_compaction', 'agent_chat_conversation')
             AND $2 = ANY(tags)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&task_tag)
    .fetch_all(&mut *tx)
    .await
    .map_err(task_db_err)?;

    let receipt_id = task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "task_conversation_deleted",
        "task",
        &task_id.to_string(),
        json!({
            "schema": "hsm.company_os.task_conversation_deleted.v1",
            "context_notes_removed": notes_removed,
            "memory_entries_removed": memory_ids.len(),
            "memory_entry_ids": memory_ids,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;
    emit_task_event(
        pool,
        task_id,
        company_id,
        "conversation_deleted",
        &actor,
        json!({
            "context_notes_removed": notes_removed,
            "memory_entries_removed": memory_ids.len(),
        }),
    )
    .await;

    Ok(Json(json!({
        "ok": true,
        "task_id": task_id,
        "context_notes_removed": notes_removed,
        "memory_entries_removed": memory_ids.len(),
        "receipt_id": receipt_id,
    })))
}

/// True when a generic note carries a label that readers treat as a harness
/// overlay: the reserved actor, or `meta.kind` (see [`note_is_harness_overlay`]).
/// Other metadata, including `artifact_kind`, stays free-form: it never
/// changes how a note renders or whether it counts as an overlay proposal.
fn note_claims_harness_overlay(actor: &str, meta: Option<&Value>) -> bool {
    const OVERLAY: &str = "harness_overlay";
    actor.trim().eq_ignore_ascii_case(OVERLAY)
        || meta
            .and_then(|meta| meta.get("kind"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(OVERLAY))
}

#[cfg(test)]
mod overlay_label_tests {
    use super::*;

    #[test]
    fn generic_notes_cannot_carry_overlay_labels() {
        assert!(note_claims_harness_overlay("harness_overlay", None));
        assert!(note_claims_harness_overlay(
            "sales-bot",
            Some(&json!({"kind": "harness_overlay"}))
        ));
        assert!(note_claims_harness_overlay(
            "sales-bot",
            Some(&json!({"kind": " Harness_Overlay "}))
        ));
        assert!(
            !note_claims_harness_overlay(
                "sales-bot",
                Some(&json!({"artifact_kind": "harness_overlay"}))
            ),
            "artifact_kind is free-form metadata and confers no overlay treatment"
        );
        assert!(!note_claims_harness_overlay(
            "sales-bot",
            Some(&json!({"kind": "mcp_operation_evidence"}))
        ));
    }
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

#[derive(Default, Deserialize)]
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
            "proposer_human_identity_id",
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
) -> Result<(String, Option<Uuid>, String), ApiError> {
    sqlx::query_as(
        r#"SELECT event.actor,membership.human_identity_id,
                  event.payload->>'proposal_digest'
           FROM governance_events event
           LEFT JOIN company_principal_tokens token
             ON token.company_id=event.company_id
            AND token.id=(event.payload#>>'{governance,principal_token_id}')::uuid
           LEFT JOIN company_human_memberships membership
             ON token.principal_kind='human_membership'
            AND membership.company_id=token.company_id
            AND membership.id=token.principal_id
           WHERE event.company_id=$1 AND event.subject_type='task' AND event.subject_id=$2
             AND event.action='harness_overlay_proposed' AND event.origin='system'
             AND event.payload->>'overlay_id'=$3
           ORDER BY event.created_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(overlay_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(task_db_err)?
    .filter(|(proposer, _, digest): &(String, Option<Uuid>, String)| {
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
        if governance.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(
                    json!({"error":"an authenticated principal token is required for harness overlays"}),
                ),
            ));
        }
        let proposal_human_authority =
            super::tool_call_approvals::active_human_decider_authority_tx(
                &mut tx,
                company_id,
                &actor,
                &governance,
            )
            .await
            .map_err(task_db_err)?;
        if promote && proposal_human_authority.is_none() {
            return Err(super::tool_call_approvals::human_membership_required());
        }
        let authenticated_verifier = if promote {
            let authority = proposal_human_authority
                .as_ref()
                .expect("promotion requires a human membership");
            Some((actor.as_str(), authority.human_identity_id))
        } else {
            None
        };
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
            let (proposer, proposer_human_identity_id, proposal_digest) =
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
            if let Some(identity) = proposer_human_identity_id {
                meta.as_object_mut()
                    .expect("overlay metadata normalized to object")
                    .insert("proposer_human_identity_id".to_string(), json!(identity));
            }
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
            Some((proposer, proposer_human_identity_id))
        } else {
            if meta
                .get("proposed_by")
                .and_then(Value::as_str)
                .is_some_and(|claimed| !separate_verifier::actors_same(claimed, &actor))
            {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error":"proposer_does_not_match_authenticated_principal",
                        "context":"harness_overlay_propose",
                    })),
                ));
            }
            let proposer = actor.clone();
            let obj = meta
                .as_object_mut()
                .expect("overlay metadata normalized to object");
            obj.insert("proposed_by".to_string(), json!(&proposer));
            obj.remove("proposer_human_identity_id");
            if let Some(authority) = proposal_human_authority.as_ref() {
                obj.insert(
                    "proposer_human_identity_id".to_string(),
                    json!(authority.human_identity_id),
                );
            }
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
            authenticated_verifier,
            recorded_proposer.as_ref().map(|(name, _)| name.as_str()),
            recorded_proposer
                .as_ref()
                .and_then(|(_, human_identity_id)| *human_identity_id),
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
                "proposer_human_identity_id":meta.get("proposer_human_identity_id"),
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

async fn get_task(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let task = sqlx::query_as::<_, TaskRow>(
        r#"SELECT id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                  owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text,
                  task_type_key
             FROM tasks WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(task_db_err)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        )
    })?;
    let snapshot = sqlx::query_as::<_, TaskRunSnapRow>(
        r#"SELECT snapshot.task_id, snapshot.run_id, snapshot.dispatch_generation,
                  CASE WHEN snapshot.run_status=$6 AND canonical.status=ANY($3)
                       THEN CASE WHEN canonical.status=$4 THEN $5 ELSE canonical.status END
                       ELSE snapshot.run_status END AS run_status,
                  snapshot.tool_calls, snapshot.log_tail,
                  CASE WHEN snapshot.run_status=$6 AND canonical.status=ANY($3)
                       THEN COALESCE(canonical.finished_at, snapshot.finished_at)
                       ELSE snapshot.finished_at END AS finished_at,
                  snapshot.updated_at
             FROM task_run_snapshots snapshot
             LEFT JOIN agent_runs canonical
               ON canonical.company_id=snapshot.company_id
              AND canonical.task_id=snapshot.task_id
              AND canonical.id=snapshot.run_id
            WHERE snapshot.company_id=$1 AND snapshot.task_id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(task_projection_terminal_run_statuses())
    .bind(RunStatus::Cancelled.as_str())
    .bind(RunStatus::Error.as_str())
    .bind(RunStatus::Running.as_str())
    .fetch_optional(pool)
    .await
    .map_err(task_db_err)?;
    let mut value = serde_json::to_value(task).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    if let Value::Object(ref mut object) = value {
        object.insert(
            "run".into(),
            snapshot.map_or(Value::Null, |run| {
                json!({
                    "run_id":run.run_id,
                    "dispatch_generation":run.dispatch_generation,
                    "status":run.run_status,
                    "tool_calls":run.tool_calls,
                    "log_tail":run.log_tail,
                    "finished_at":run.finished_at,
                    "updated_at":run.updated_at,
                })
            }),
        );
    }
    Ok(Json(redact_value(&json!({ "task": value }))))
}

/// Begin the read-only transaction used by the operator verification endpoint.
///
/// Verification is a sensitive projection: transport bearer authentication
/// alone is not enough to read the replay evidence.  Keep principal admission
/// and every replay/drift query on the same tenant-bound snapshot so a caller
/// cannot verify one version and receive evidence from another.
async fn begin_task_verification_read<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Transaction<'a, Postgres>, ApiError> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::tenant_context_db_err("task verification transaction", error))?;
    let company_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.companies WHERE id=$1)")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(task_db_err)?;
    if !company_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, headers).await?;
    Ok(tx)
}

async fn task_verification_history_present(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(bool, bool, bool, bool, bool, bool), ApiError> {
    sqlx::query_as::<_, (bool, bool, bool, bool, bool, bool)>(
        r#"SELECT
               EXISTS(
                   SELECT 1 FROM public.company_task_state_events
                    WHERE company_id=$1 AND task_id=$2
               ) AS state_history,
               EXISTS(
                   SELECT 1 FROM public.company_task_metadata_events
                    WHERE company_id=$1 AND task_id=$2
               ) AS metadata_history,
               EXISTS(
                   SELECT 1 FROM public.company_task_context_events
                    WHERE company_id=$1 AND task_id=$2
               ) AS context_history,
               EXISTS(
                   SELECT 1 FROM public.company_task_operational_events
                    WHERE company_id=$1 AND task_id=$2
               ) AS operational_history,
               EXISTS(
                   SELECT 1 FROM public.company_task_run_snapshot_events
                    WHERE company_id=$1 AND task_id=$2
               ) AS run_snapshot_history,
               EXISTS(
                   SELECT 1 FROM public.task_run_snapshots
                    WHERE company_id=$1 AND task_id=$2
               ) AS run_snapshot_projection"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)
}

async fn query_task_verification_drift(
    tx: &mut Transaction<'_, Postgres>,
    query: &str,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<Value>, ApiError> {
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(query)
        .bind(company_id)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| {
            // Replay functions deliberately raise on a version gap, invalid
            // predecessor, or unsupported schema.  A verification endpoint
            // must fail closed instead of turning that database error into a
            // success-shaped response.
            tracing::error!(
                target: "hsm.company_os.verification",
                %company_id,
                %task_id,
                error = %error,
                "task projection verification query failed"
            );
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "authoritative task verification failed",
                    "code": "task_verification_unavailable",
                })),
            )
        })?;
    Ok(row.map(|value| value.0))
}

fn task_verification_history_missing(task_id: Uuid, projection: &str) -> Value {
    json!({
        "task_id": task_id,
        "projection": projection,
        "aggregate_version": Value::Null,
        "projected_snapshot": Value::Null,
        "replayed_snapshot": Value::Null,
        "history_present": false,
        "has_drift": true,
        "drift_kind": "history_missing",
    })
}

fn mark_task_verification_history(mut value: Value) -> Value {
    if let Value::Object(ref mut object) = value {
        object.insert("history_present".to_owned(), Value::Bool(true));
    }
    value
}

fn verification_has_drift(value: &Value) -> bool {
    value
        .get("has_drift")
        .and_then(Value::as_bool)
        // A malformed server row is not evidence of a healthy projection.
        .unwrap_or(true)
}

fn verification_drift_kind(value: &Value) -> &str {
    value
        .get("drift_kind")
        .and_then(Value::as_str)
        .unwrap_or("verification_invalid")
}

async fn verify_task(
    State(state): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = begin_task_verification_read(&state, company_id, &headers).await?;
    let task_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.tasks WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    if !task_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }

    let (
        state_history,
        metadata_history,
        context_history,
        operational_history,
        run_snapshot_history,
        run_snapshot_projection,
    ) = task_verification_history_present(&mut tx, company_id, task_id).await?;

    let state = if state_history {
        query_task_verification_drift(
            &mut tx,
            // The legacy state drift function scans every task in a company.
            // Verification is a single-aggregate read: replay only the task
            // requested here so corrupt history for an unrelated task cannot
            // turn an otherwise healthy verification into an unavailable one.
            r#"SELECT to_jsonb(drift)
                 FROM (
                    SELECT $2::uuid AS task_id,
                           task.state AS projected_state,
                           replay.state AS replayed_state,
                           replay.aggregate_version,
                           CASE
                               WHEN replay.deleted AND task.id IS NULL THEN FALSE
                               WHEN NOT replay.deleted
                                    AND task.id IS NOT NULL
                                    AND task.state IS NOT DISTINCT FROM replay.state THEN FALSE
                               ELSE TRUE
                           END AS has_drift,
                           CASE
                               WHEN replay.deleted AND task.id IS NULL THEN 'deleted_in_sync'
                               WHEN replay.deleted AND task.id IS NOT NULL THEN 'deleted_projection_present'
                               WHEN task.id IS NULL THEN 'projection_missing'
                               WHEN task.state IS DISTINCT FROM replay.state THEN 'state_mismatch'
                               ELSE 'in_sync'
                           END AS drift_kind
                      FROM public.company_replay_task_state($1,$2) AS replay
                      LEFT JOIN public.tasks AS task
                        ON task.company_id=$1 AND task.id=$2
                 ) AS drift"#,
            company_id,
            task_id,
        )
        .await?
        .map(mark_task_verification_history)
        .unwrap_or_else(|| task_verification_history_missing(task_id, "state"))
    } else {
        task_verification_history_missing(task_id, "state")
    };
    let metadata = if metadata_history {
        query_task_verification_drift(
            &mut tx,
            // See the state query above: keep this replay bounded to one task
            // instead of invoking the company-wide compatibility function.
            r#"SELECT to_jsonb(drift)
                 FROM (
                    SELECT $2::uuid AS task_id,
                           projected.projected_metadata,
                           replay.metadata AS replayed_metadata,
                           replay.aggregate_version,
                           CASE
                               WHEN replay.deleted AND task.id IS NULL THEN FALSE
                               WHEN NOT replay.deleted
                                    AND task.id IS NOT NULL
                                    AND projected.projected_metadata IS NOT DISTINCT FROM replay.metadata THEN FALSE
                               ELSE TRUE
                           END AS has_drift,
                           CASE
                               WHEN replay.deleted AND task.id IS NULL THEN 'deleted_in_sync'
                               WHEN replay.deleted AND task.id IS NOT NULL THEN 'deleted_projection_present'
                               WHEN task.id IS NULL THEN 'projection_missing'
                               WHEN projected.projected_metadata IS DISTINCT FROM replay.metadata THEN 'metadata_mismatch'
                               ELSE 'in_sync'
                           END AS drift_kind
                      FROM public.company_replay_task_metadata($1,$2) AS replay
                      LEFT JOIN public.tasks AS task
                        ON task.company_id=$1 AND task.id=$2
                      CROSS JOIN LATERAL (
                          SELECT public.company_task_metadata_current_snapshot($1,$2) AS projected_metadata
                      ) AS projected
                 ) AS drift"#,
            company_id,
            task_id,
        )
        .await?
        .map(mark_task_verification_history)
        .unwrap_or_else(|| task_verification_history_missing(task_id, "metadata"))
    } else {
        task_verification_history_missing(task_id, "metadata")
    };
    let context = if context_history {
        query_task_verification_drift(
            &mut tx,
            "SELECT to_jsonb(drift) FROM public.company_task_context_projection_drift($1,$2) AS drift",
            company_id,
            task_id,
        )
        .await?
        .map(mark_task_verification_history)
        .unwrap_or_else(|| task_verification_history_missing(task_id, "context"))
    } else {
        task_verification_history_missing(task_id, "context")
    };
    let operational = if operational_history {
        query_task_verification_drift(
            &mut tx,
            "SELECT to_jsonb(drift) FROM public.company_task_operational_projection_drift($1,$2) AS drift",
            company_id,
            task_id,
        )
        .await?
        .map(mark_task_verification_history)
        .unwrap_or_else(|| task_verification_history_missing(task_id, "operational"))
    } else {
        task_verification_history_missing(task_id, "operational")
    };

    // A task without a run has no task-run snapshot aggregate yet.  That is a
    // supported pre-execution state, not a projection drift.  Once either the
    // projection or its immutable history exists, both sides become required.
    let run_snapshot = if run_snapshot_history || run_snapshot_projection {
        if run_snapshot_history {
            query_task_verification_drift(
                &mut tx,
                "SELECT to_jsonb(drift) FROM public.company_task_run_snapshot_projection_drift($1,$2) AS drift",
                company_id,
                task_id,
            )
            .await?
            .map(mark_task_verification_history)
            .unwrap_or_else(|| task_verification_history_missing(task_id, "run_snapshot"))
        } else {
            task_verification_history_missing(task_id, "run_snapshot")
        }
    } else {
        json!({
            "task_id": task_id,
            "projection": "run_snapshot",
            "aggregate_version": Value::Null,
            "history_present": false,
            "projection_present": false,
            "has_drift": false,
            "drift_kind": "not_present",
            "supported": false,
        })
    };

    let evidence = json!({
        "state": state,
        "metadata": metadata,
        "context": context,
        "operational": operational,
        "run_snapshot": run_snapshot,
    });
    let drift_values = [
        &evidence["state"],
        &evidence["metadata"],
        &evidence["context"],
        &evidence["operational"],
        &evidence["run_snapshot"],
    ];
    let has_drift = drift_values
        .iter()
        .any(|value| verification_has_drift(value));
    let drift_kind = [
        "state",
        "metadata",
        "context",
        "operational",
        "run_snapshot",
    ]
    .into_iter()
    .find_map(|name| {
        let value = &evidence[name];
        verification_has_drift(value).then(|| verification_drift_kind(value))
    })
    .unwrap_or("in_sync");
    let response = json!({
        "schema": "hsm.company_os.task_verification.v1",
        "company_id": company_id,
        "task_id": task_id,
        "verification_supported": true,
        "verified": !has_drift,
        "has_drift": has_drift,
        "drift_kind": drift_kind,
        "aggregate_versions": {
            "state": evidence["state"].get("aggregate_version"),
            "metadata": evidence["metadata"].get("aggregate_version"),
            "context": evidence["context"].get("aggregate_version"),
            "operational": evidence["operational"].get("aggregate_version"),
            "run_snapshot": evidence["run_snapshot"].get("aggregate_version"),
        },
        "evidence": evidence,
    });
    tx.commit()
        .await
        .map_err(|error| super::db_err("task verification commit", error))?;
    Ok(Json(redact_value(&response)))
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
                  owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text,
                  task_type_key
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
                  CASE WHEN snapshot.run_status=$6 AND canonical.status=ANY($3)
                       THEN CASE WHEN canonical.status=$4 THEN $5 ELSE canonical.status END
                       ELSE snapshot.run_status END AS run_status,
                  snapshot.tool_calls, snapshot.log_tail,
                  CASE WHEN snapshot.run_status=$6 AND canonical.status=ANY($3)
                       THEN COALESCE(canonical.finished_at, snapshot.finished_at)
                       ELSE snapshot.finished_at END AS finished_at,
                  snapshot.updated_at
           FROM task_run_snapshots snapshot
           JOIN tasks task
             ON task.company_id=snapshot.company_id
            AND task.id=snapshot.task_id
           LEFT JOIN agent_runs canonical
             ON canonical.company_id=snapshot.company_id
            AND canonical.task_id=snapshot.task_id
            AND canonical.id=snapshot.run_id
           WHERE snapshot.company_id = $1
             AND snapshot.task_id=ANY($2)
           AND (
                 task.state NOT IN ('done','closed')
                 OR snapshot.run_id=task.terminal_run_id
                 -- Older terminal settlements can have a durable snapshot
                 -- before the task projection receives terminal_run_id. Keep
                 -- that one-per-task snapshot visible so worker pollers and
                 -- operators can still read the verified terminal result.
                 OR task.terminal_run_id IS NULL
             )"#,
    )
    .bind(company_id)
    .bind(&task_ids)
    .bind(task_projection_terminal_run_statuses())
    .bind(RunStatus::Cancelled.as_str())
    .bind(RunStatus::Error.as_str())
    .bind(RunStatus::Running.as_str())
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
                        "run_id": s.run_id,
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
#[derive(Default)]
pub(crate) struct CreateTaskBody {
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) specification: Option<String>,
    /// Paths relative to company `hsmii_home` workspace (Paperclip-style pointers).
    #[serde(default)]
    pub(crate) workspace_attachment_paths: Option<Vec<String>>,
    /// Links to skills, SOPs, tools, packs, or agent templates: strings or `{ "kind", "ref" }`.
    #[serde(default)]
    pub(crate) capability_refs: Option<Vec<Value>>,
    /// Normalized flat-intake hints. All channels collapse to one TaskEnvelope before bead routing.
    #[serde(default)]
    pub(crate) source: Option<String>,
    #[serde(default)]
    pub(crate) source_ref: Option<String>,
    #[serde(default)]
    pub(crate) intent: Option<String>,
    #[serde(default)]
    pub(crate) project_hint: Option<String>,
    #[serde(default)]
    pub(crate) customer_hint: Option<String>,
    #[serde(default)]
    pub(crate) evidence_refs: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) dedupe_keys: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) tags: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) primary_goal_id: Option<Uuid>,
    #[serde(default)]
    pub(crate) project_id: Option<Uuid>,
    #[serde(default)]
    pub(crate) owner_persona: Option<String>,
    /// Identity claim for governance attribution. When a principal token is
    /// presented this must equal the authenticated principal (or "operator").
    /// Distinct from `owner_persona`, which only *assigns* the task and may name
    /// any persona.
    #[serde(default)]
    pub(crate) actor: Option<String>,
    /// Pre-assign to a specific agent persona slug. Validated against company_agents roster.
    #[serde(default)]
    pub(crate) checked_out_by: Option<String>,
    #[serde(default)]
    pub(crate) parent_task_id: Option<Uuid>,
    /// Execution provenance injected by Company OS tools. Direct human/API
    /// task creation may omit it; a rule-spawned subagent may not use the
    /// generic create-task path to delegate around the depth fence.
    #[serde(default)]
    pub(crate) execution_task_id: Option<Uuid>,
    #[serde(default)]
    pub(crate) spawned_by_rule_id: Option<Uuid>,
    /// Declared dependency: this task cannot start until the referenced task completes.
    #[serde(default)]
    pub(crate) blocked_by_task_id: Option<Uuid>,
    /// Optional deadline (ISO 8601). Surfaced in dashboard overdue alerts and SLA tracking.
    #[serde(default)]
    pub(crate) due_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Task queue ordering (higher runs first in `ORDER BY priority DESC`). Omitted or reviewer-deferred uses 0.
    #[serde(default)]
    pub(crate) priority: Option<i32>,
    /// Stable label grouping recurring work: the template id when the task
    /// comes from the task-template library, otherwise a stable slug.
    /// Omitted means unknown. Write-once in the database.
    #[serde(default)]
    pub(crate) task_type_key: Option<String>,
}

pub(crate) struct CanonicalTaskCreation {
    pub(crate) task: TaskRow,
    pub(crate) flat_intake: Value,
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

fn validate_web_clone_source_ref(raw: Option<&str>) -> Result<(), ApiError> {
    let Some(source_ref) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_web_clone_source_url",
                "code": "invalid_web_clone_source_url",
                "message": "web-clone tasks require a public http/https source_ref",
            })),
        ));
    };
    let url = validate_outbound_url(source_ref).map_err(|message| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_web_clone_source_url",
                "code": "invalid_web_clone_source_url",
                "message": message,
            })),
        )
    })?;
    let sensitive_query = [
        "token",
        "secret",
        "password",
        "passwd",
        "api_key",
        "api-key",
        "access_token",
        "signature",
        "auth",
    ];
    if url.query_pairs().any(|(key, _)| {
        let key = key.to_ascii_lowercase();
        sensitive_query
            .iter()
            .any(|candidate| key.contains(candidate))
    }) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "invalid_web_clone_source_url",
                "code": "invalid_web_clone_source_url",
                "message": "source_ref must not contain credential-like query parameters",
            })),
        ));
    }
    Ok(())
}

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
    use crate::control_loop_metrics::{Phase, PhaseOutcome, PhaseTimer};
    let timer = PhaseTimer::start(Phase::Signal);
    let result = create_task_inner(st, company_id, headers, body).await;
    timer.finish(if result.is_ok() {
        PhaseOutcome::Ok
    } else {
        PhaseOutcome::Failed
    });
    result
}

async fn create_task_inner(
    st: ConsoleState,
    company_id: Uuid,
    headers: HeaderMap,
    body: CreateTaskBody,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    // Preserve the public route's early validation and stable idempotency hash;
    // the deep transactional seam repeats this check because it has non-HTTP callers.
    let title = redact_text(body.title.trim());
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }
    let claimed_actor = body.actor.clone().unwrap_or_default();
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &claimed_actor, "operator").await?;
    register_task_idempotency_tx(
        &mut tx,
        company_id,
        &headers,
        "task_create",
        &json!({
            "title": title,
            "primary_goal_id": body.primary_goal_id,
            "project_id": body.project_id,
            "parent_task_id": body.parent_task_id,
        }),
    )
    .await?;
    let created = match create_task_tx(&mut tx, company_id, &actor, &governance, body).await {
        Ok(created) => created,
        Err(refusal) => {
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %error, "task creation refusal rollback failed");
            }
            if refusal.0.is_client_error() {
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    &actor,
                    "task_create_refused",
                    "company",
                    company_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    tx.commit().await.map_err(task_db_err)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "task": created.task,
            "flat_intake": created.flat_intake,
        })),
    ))
}

pub(crate) async fn create_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    body: CreateTaskBody,
) -> Result<CanonicalTaskCreation, ApiError> {
    insert_task_tx(
        tx,
        company_id,
        actor,
        governance,
        body,
        Assignment::ChosenByActor,
    )
    .await
}

/// Create a task whose owner this host fixed itself. The caller must have
/// authenticated the actor for that exact operation and must not let the actor
/// influence `owner_persona`; nothing here checks who may be assigned.
pub(crate) async fn create_task_for_host_owner_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    body: CreateTaskBody,
) -> Result<CanonicalTaskCreation, ApiError> {
    insert_task_tx(
        tx,
        company_id,
        actor,
        governance,
        body,
        Assignment::FixedByHost,
    )
    .await
}

/// Who picked the assignee, and so whether the actor must be allowed to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Assignment {
    ChosenByActor,
    FixedByHost,
}

async fn insert_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    body: CreateTaskBody,
    assignment: Assignment,
) -> Result<CanonicalTaskCreation, ApiError> {
    let title = redact_text(body.title.trim());
    if title.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title required" })),
        ));
    }
    let task_type_key =
        company_os_core::task_type::parse_task_type_key(body.task_type_key.as_deref())
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    let mut ancestry_json = json!([]);
    if let Some(gid) = body.primary_goal_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM goals WHERE id = $1 AND company_id = $2)",
        )
        .bind(gid)
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(task_db_err)?;
        if !ok {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "primary_goal_id not in company" })),
            ));
        }
        let chain = compute_goal_ancestry_tx(tx, company_id, gid)
            .await
            .map_err(task_db_err)?;
        ancestry_json = serde_json::to_value(&chain).unwrap_or(json!([]));
    }

    let mut project_uuid: Option<Uuid> = None;
    if let Some(pid) = body.project_id {
        let ok = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = $1 AND company_id = $2)",
        )
        .bind(pid)
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(task_db_err)?;
        if !ok {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "project_id not in company" })),
            ));
        }
        project_uuid = Some(pid);
    }

    if assignment == Assignment::ChosenByActor {
        if body
            .owner_persona
            .as_deref()
            .is_some_and(|owner| !owner.trim().is_empty())
            || body
                .checked_out_by
                .as_deref()
                .is_some_and(|assignee| !assignee.trim().is_empty())
        {
            assignment_mutation_guard_tx(tx, company_id, actor, governance).await?;
        }
        // "a task assignment, not an identity assertion" is exactly why this check belongs
        // here: being allowed to create a task says nothing about who may be put on it.
        // `checked_out_by` lands the work on its holder just as `owner_persona` does, so
        // both are bounded by the same subtree.
        enforce_assignment_within_subtree_tx(
            tx,
            company_id,
            actor,
            body.owner_persona.as_deref(),
            "owner_persona",
        )
        .await?;
        enforce_assignment_within_subtree_tx(
            tx,
            company_id,
            actor,
            body.checked_out_by.as_deref(),
            "checked_out_by",
        )
        .await?;
    }
    if let Some(execution_task_id) = body.execution_task_id {
        let spawned_by_rule_id: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT spawned_by_rule_id FROM tasks WHERE id=$1 AND company_id=$2 FOR SHARE",
        )
        .bind(execution_task_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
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
            .fetch_one(&mut **tx)
            .await
            .map_err(task_db_err)?;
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
        .fetch_one(&mut **tx)
        .await
        .map_err(task_db_err)?;
        if !valid {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"spawned_by_rule_id not in company"})),
            ));
        }
    }
    let display_n = next_task_display_number_tx(tx, company_id)
        .await
        .map_err(task_db_err)?;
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
    let web_clone_requested = super::capability_integrity::required_capability_refs(&caps_json)
        .iter()
        .any(|reference| {
            reference.kind.eq_ignore_ascii_case("skill")
                && reference.reference.eq_ignore_ascii_case("web-clone")
        });
    if web_clone_requested {
        validate_web_clone_source_ref(body.source_ref.as_deref())?;
    }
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
            .fetch_one(&mut **tx)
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
                              blocked_by_task_id, due_at, display_number, priority, task_type_key)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text,
                     task_type_key"#,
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
    .bind(&task_type_key)
    .fetch_one(&mut **tx)
    .await
    .map_err(task_db_err)?;
    super::human_preferences::bind_task_subject_tx(
        tx,
        company_id,
        row.id,
        row.parent_task_id,
        governance,
    )
    .await
    .map_err(task_db_err)?;
    // Part of the same transaction as the task insert: if the receipt fails we
    // must roll the task back too, not silently ship a 201 for a task that the
    // aborted transaction will discard at commit.
    task_mutation_receipt_tx(
        tx,
        company_id,
        actor,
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
            "task_type_key": &row.task_type_key,
            "flat_intake": flat_intake.clone(),
        }),
        governance,
    )
    .await?;

    super::execution_log::append_tx(
        tx,
        row.id,
        company_id,
        "created",
        actor,
        json!({ "title": &row.title, "owner_persona": &row.owner_persona }),
    )
    .await
    .map_err(task_db_err)?;

    Ok(CanonicalTaskCreation {
        task: row,
        flat_intake,
    })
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
    // Match the bound create_task_tx applies at insert time (line ~2589) so this
    // endpoint cannot push the row into a priority state creation could never
    // produce.
    let priority_val = body.priority.map(|p| p.clamp(-1000, 1000));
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
    .bind(priority_val)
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
    task_mutation_receipt_tx(&mut tx, company_id, &actor, "task_sla_updated", "task", &task_id.to_string(), json!({"due_at":body.due_at,"sla_policy":sla_policy,"escalate_after":body.escalate_after,"status_reason":status_reason,"priority":priority_val}), &governance).await?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(redact_value(&json!({ "task": task }))))
}

/// `GET /api/company/tasks/:task_id/metadata` — expose the canonical replayed
/// metadata aggregate and its event-log version. The mutable `tasks` row is
/// used only to resolve the tenant and verify that the projection is live.
async fn get_task_metadata(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company_id: Option<Uuid> = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(task_db_err)?;
    let Some(company_id) = company_id else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT metadata, aggregate_version, deleted \
           FROM company_replay_task_metadata($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .map_err(task_db_err)?;
    Ok(Json(redact_value(&json!({
        "task_id": task_id,
        "company_id": company_id,
        "metadata": replay.0.map(|value| value.0).unwrap_or(Value::Null),
        "aggregate_version": replay.1,
        "deleted": replay.2,
    }))))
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
    owner_persona: Option<String>,
    #[serde(default)]
    actor: Option<String>,
    /// Optional optimistic-concurrency fence for the immutable task-metadata
    /// aggregate. Omitting it preserves compatibility with older callers.
    #[serde(default)]
    expected_version: Option<i64>,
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
        && body.owner_persona.is_none()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "specification, workspace_attachment_paths, capability_refs, or owner_persona required" }),
            ),
        ));
    }
    if body.expected_version.is_some_and(|version| version < 1) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "expected_version must be a positive aggregate version"
            })),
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
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let claimed = body.actor.as_deref().unwrap_or("operator");
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, claimed, "operator").await?;
    if body
        .owner_persona
        .as_deref()
        .is_some_and(|owner| !owner.trim().is_empty())
    {
        assignment_mutation_guard_tx(&mut tx, company_id, &actor, &governance).await?;
    }
    enforce_assignment_within_subtree_tx(
        &mut tx,
        company_id,
        &actor,
        body.owner_persona.as_deref(),
        "owner_persona",
    )
    .await?;
    // `task_company_id_tx` holds the task row before the authority lock and
    // this event-row lock, matching the database trigger's predecessor check
    // and preventing a stale expected_version from slipping into UPDATE.
    let current_version: i64 = sqlx::query_scalar(
        r#"SELECT aggregate_version
             FROM company_task_metadata_events
            WHERE company_id=$1 AND task_id=$2
            ORDER BY aggregate_version DESC
            LIMIT 1
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    if let Some(expected_version) = body.expected_version {
        if current_version != expected_version {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "task metadata changed after the caller event-log snapshot",
                    "code": "task_metadata_version_stale",
                    "expected_version": expected_version,
                    "current_version": current_version,
                })),
            ));
        }
    }
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            specification = COALESCE($2, specification),
            workspace_attachment_paths = COALESCE($3, workspace_attachment_paths),
            capability_refs = COALESCE($4, capability_refs),
            owner_persona = COALESCE($5, owner_persona),
            updated_at = NOW()
           WHERE id = $1
           RETURNING id, company_id, primary_goal_id, project_id, goal_ancestry, title, specification, workspace_attachment_paths, capability_refs, state,
                     owner_persona, parent_task_id, spawned_by_rule_id, checked_out_by, checked_out_until, priority, display_number, requires_human, due_at, blocked_by_task_id, created_at::text"#,
    )
    .bind(task_id)
    .bind(body.specification.as_deref().map(redact_text))
    .bind(ws_bind)
    .bind(caps_bind)
    .bind(body.owner_persona.as_deref().map(redact_text))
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
            "owner_persona":&task.owner_persona,
        }),
        &governance,
    )
    .await?;
    let aggregate_version: i64 = sqlx::query_scalar(
        r#"SELECT aggregate_version
             FROM company_task_metadata_events
            WHERE company_id=$1 AND task_id=$2
            ORDER BY aggregate_version DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(redact_value(&json!({
        "task": task,
        "aggregate_version": aggregate_version,
    }))))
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
    #[serde(default)]
    webauthn_ceremony_id: Option<Uuid>,
    #[serde(default)]
    webauthn_response: Option<webauthn_rs::prelude::PublicKeyCredential>,
}

#[derive(Deserialize)]
struct PostChannelTaskDecisionRequestBody {
    proposed_state: String,
    source_channel_id: Uuid,
    idempotency_key: String,
    body: String,
    #[serde(default)]
    actor: String,
    #[serde(default)]
    reason: String,
}

async fn post_channel_task_decision_request(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(task_id): Path<Uuid>,
    Json(body): Json<PostChannelTaskDecisionRequestBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let proposed_state = body.proposed_state.trim().to_ascii_lowercase();
    if !matches!(proposed_state.as_str(), "done" | "closed") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"proposed_state must be done|closed"})),
        ));
    }
    let reason = redact_text(body.reason.trim());
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "agent").await?;
    let (source_message, created) = super::agent_channel::request_task_state_decision_tx(
        &mut tx,
        company_id,
        body.source_channel_id,
        &actor,
        &body.idempotency_key,
        &body.body,
        task_id,
        &proposed_state,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    if !created {
        let already_recorded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='channel_task_decision_requested' AND subject_type='task' AND subject_id=$2 AND payload->>'source_message_id'=$3)",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .bind(source_message.id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(task_db_err)?;
        if already_recorded {
            tx.rollback().await.map_err(task_db_err)?;
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "ok":true,
                    "idempotent":true,
                    "task_id":task_id,
                    "proposed_state":proposed_state,
                    "source_channel_id":body.source_channel_id,
                    "source_message_id":source_message.id,
                })),
            ));
        }
    }
    sqlx::query(
        r#"UPDATE tasks SET requires_human=TRUE,
              status_reason='channel_decision_request:' || $2::text || ':' || $3::text,
              updated_at=NOW()
           WHERE company_id=$1 AND id=$4"#,
    )
    .bind(company_id)
    .bind(body.source_channel_id)
    .bind(source_message.id)
    .bind(task_id)
    .execute(&mut *tx)
    .await
    .map_err(task_db_err)?;
    task_mutation_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "channel_task_decision_requested",
        "task",
        &task_id.to_string(),
        json!({
            "schema":"company_os.channel_task_decision_request.v1",
            "proposed_state":proposed_state,
            "reason":reason,
            "source_channel_id":body.source_channel_id,
            "source_message_id":source_message.id,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(task_db_err)?;
    emit_task_event(
        pool,
        task_id,
        company_id,
        "requires_human",
        &actor,
        json!({
            "requires_human":true,
            "proposed_state":proposed_state,
            "source_channel_id":body.source_channel_id,
            "source_message_id":source_message.id,
        }),
    )
    .await;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok":true,
            "task_id":task_id,
            "proposed_state":proposed_state,
            "source_channel_id":body.source_channel_id,
            "source_message_id":source_message.id,
        })),
    ))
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
    super::event_provenance::install_from_headers_tx(&mut tx, &headers).await?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let principal = super::http_api::require_human_approval_principal_tx(
        &mut tx,
        company_id,
        &headers,
        &body.actor,
    )
    .await;
    let (actor, governance) = match principal {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                if let Err(error) = tx.rollback().await {
                    tracing::warn!(%company_id, %task_id, %error, "task decision refusal rollback failed");
                }
                let requested_actor =
                    (!body.actor.trim().is_empty()).then(|| body.actor.trim().to_owned());
                super::http_worker::record_dispatch_refusal(
                    &st,
                    company_id,
                    task_id,
                    requested_actor,
                    hsm_agent_runtime::RuntimeSurface::Console,
                    refusal.0,
                    &refusal.1 .0,
                    None,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    require_human_task_authority_tx(&mut tx, company_id, &actor, &governance).await?;
    let task_identity: (Option<Uuid>, SqlxJson<Value>, String, bool, String) = sqlx::query_as(
        "SELECT parent_task_id,capability_refs,state,requires_human,updated_at::text FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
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
    let approval_payload = super::webauthn_api::task_decision_signing_payload(
        task_id,
        decision,
        &reason,
        &task_identity.2,
        task_identity.3,
        &task_identity.4,
    );
    let webauthn_assertion = super::webauthn_api::verify_human_approval_tx(
        &mut tx,
        company_id,
        &actor,
        body.webauthn_ceremony_id,
        body.webauthn_response.as_ref(),
        &approval_payload,
    )
    .await?;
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
        json!({
            "decision_mode":decision,
            "reason":reason,
            "approval_payload":approval_payload,
            "webauthn":webauthn_assertion
                .as_ref()
                .map(super::webauthn_api::assertion_receipt_evidence),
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
        let (actor, _) = task_authority_guard_tx(
            &mut pre_tx,
            company_id,
            &headers,
            &body.actor,
            "agent",
            false,
        )
        .await?;
        pre_tx.commit().await.map_err(task_db_err)?;
        (company_id, actor)
    };
    let reason = redact_text(body.reason.trim());
    let requires_human = body.requires_human;
    let reputation_score = match ReputationSubject::agent(company_id, &pre_actor) {
        Some(subject) => Some(query(&subject).await),
        None => None,
    };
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
    if let Some(reputation_score) = &reputation_score {
        record_event(
            Some(pool),
            Some(task.company_id),
            Some(task.id),
            None,
            Some(&actor),
            if requires_human { "approval" } else { "query" },
            reputation_score,
            json!({
                "surface": "company_task_requires_human",
                "requested_requires_human": body.requires_human,
                "effective_requires_human": requires_human,
                "reason": reason.clone(),
            }),
        )
        .await;
    }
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
        task_authority_guard_tx(&mut auth_tx, company_id, &headers, &agent, "agent", false).await?;
        auth_tx.commit().await.map_err(task_db_err)?;
    }
    enforce_runtime_budget_stop(pool, company_id, &agent).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| task_db_err(sqlx::Error::Protocol(error.to_string())))?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &agent, "agent").await?;
    let observed = super::task_admission::check_checkout_admission_observed_tx(
        &mut tx, company_id, task_id, &agent,
    )
    .await
    .map_err(task_db_err)?;
    crate::control_loop_metrics::record(|metrics| {
        metrics.observe_lock_wait(
            crate::control_loop_metrics::LockKind::TaskCheckout,
            observed.lock_wait.as_secs_f64(),
        )
    });
    let admission = observed.admission;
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
    // A checkout claims an open task; a task in any other state keeps its
    // state and only the checkout fields move. The transition authority
    // performs the claim; "not open" is the one refusal this route tolerates.
    match super::task_state::transition_tx(
        &mut tx,
        task_id,
        company_id,
        Some(super::task_state::TaskState::Open),
        super::task_state::TaskState::InProgress,
        &agent,
        "checkout",
    )
    .await
    {
        Ok(_)
        | Err(super::task_state::TransitionError::Refused(
            super::task_state::TransitionRefusal::Unexpected { .. }
            | super::task_state::TransitionRefusal::NotFound,
        )) => {}
        Err(error) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            ));
        }
    }
    let row = sqlx::query_as::<_, TaskRow>(
        r#"UPDATE tasks SET
            checked_out_by = $1,
            checked_out_until = NOW() + ($2::bigint * INTERVAL '1 second'),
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
    /// Optimistic-concurrency fence for the immutable task-state aggregate.
    /// `None` preserves compatibility with older callers; when supplied it
    /// must equal the latest `company_task_state_events.aggregate_version`.
    #[serde(default)]
    expected_version: Option<i64>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    source_revision: Option<String>,
    #[serde(default)]
    source_channel_id: Option<Uuid>,
    #[serde(default)]
    source_message_id: Option<Uuid>,
    #[serde(default)]
    webauthn_ceremony_id: Option<Uuid>,
    #[serde(default)]
    webauthn_response: Option<webauthn_rs::prelude::PublicKeyCredential>,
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
    if body.expected_version.is_some_and(|version| version < 1) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "expected_version must be a positive aggregate version"
            })),
        ));
    }
    let mut tx = pool.begin().await.map_err(task_db_err)?;
    let company_id = task_company_id_tx(&mut tx, task_id).await?;
    let (actor, governance) =
        task_mutation_guard_tx(&mut tx, company_id, &headers, &body.actor, "operator").await?;
    let human_authority =
        require_human_task_authority_tx(&mut tx, company_id, &actor, &governance).await;
    let agent_own_task = human_authority.is_err()
        && agent_own_task_state_authority_tx(
            &mut tx,
            company_id,
            task_id,
            &actor,
            &governance,
            &state,
        )
        .await?;
    if let (Err(refusal), false) = (human_authority, agent_own_task) {
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %task_id, %error, "task state refusal rollback failed");
        }
        super::execution_log::append_fire_and_forget(
            pool,
            task_id,
            company_id,
            "dispatch_refused",
            &actor,
            json!({
                "reason": refusal.1 .0.get("error").and_then(Value::as_str).unwrap_or("task_authority_required"),
                "http_status": refusal.0.as_u16(),
                "detail": refusal.1 .0.clone(),
            }),
        )
        .await;
        return Err(refusal);
    }
    let (current_state, current_requires_human, current_updated_at, current_status_reason): (
        String,
        bool,
        String,
        Option<String>,
    ) =
        sqlx::query_as("SELECT state,requires_human,updated_at::text,status_reason FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(task_db_err)?;
    let current_version: i64 = sqlx::query_scalar(
        r#"SELECT aggregate_version
             FROM company_task_state_events
            WHERE company_id=$1 AND task_id=$2
            ORDER BY aggregate_version DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    if let Some(expected_version) = body.expected_version {
        if current_version != expected_version {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "task state changed after the caller event-log snapshot",
                    "code": "task_state_version_stale",
                    "expected_version": expected_version,
                    "current_version": current_version,
                    "current_state": current_state,
                })),
            ));
        }
    }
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
                    "current_version":current_version,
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
    let mut channel_approval_payload = None;
    let mut channel_webauthn_assertion = None;
    if matches!(current_state.as_str(), "done" | "closed")
        && (body.webauthn_ceremony_id.is_some() || body.webauthn_response.is_some())
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"an already-terminal task cannot consume a fresh approval assertion",
                "code":"task_already_terminal",
            })),
        ));
    }
    if matches!(state.as_str(), "done" | "closed")
        && current_status_reason
            .as_deref()
            .is_some_and(|reason| reason.starts_with("channel_decision_request:"))
    {
        let persisted_source = current_status_reason
            .as_deref()
            .and_then(|reason| reason.strip_prefix("channel_decision_request:"))
            .and_then(|ids| ids.split_once(':'))
            .and_then(|(channel_id, message_id)| {
                Some((
                    Uuid::parse_str(channel_id).ok()?,
                    Uuid::parse_str(message_id).ok()?,
                ))
            })
            .ok_or_else(|| {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"persisted channel completion source is malformed",
                        "code":"channel_decision_source_malformed",
                    })),
                )
            })?;
        let (Some(source_channel_id), Some(source_message_id)) =
            (body.source_channel_id, body.source_message_id)
        else {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"channel completion request requires its source channel and message",
                    "code":"channel_decision_source_required",
                })),
            ));
        };
        if persisted_source != (source_channel_id, source_message_id) {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"channel completion source does not match the pending request",
                    "code":"channel_decision_source_stale",
                })),
            ));
        }
        let typed_request: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1
                   FROM agent_channel_messages message
                   CROSS JOIN LATERAL jsonb_array_elements(message.attachment_refs) attachment
                   WHERE message.company_id=$1
                     AND message.id=$2
                     AND message.channel_id=$3
                     AND message.task_id=$4
                     AND attachment->>'kind'='task_state_decision'
                     AND attachment->>'proposed_state'=$5
                     AND attachment->>'ref'=
                         'company-os://tasks/' || $4::text || '/decisions/' ||
                         message.idempotency_key
               )"#,
        )
        .bind(company_id)
        .bind(source_message_id)
        .bind(source_channel_id)
        .bind(task_id)
        .bind(&state)
        .fetch_one(&mut *tx)
        .await
        .map_err(task_db_err)?;
        if !typed_request {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"channel completion source is not the typed pending task-state request",
                    "code":"channel_decision_evidence_invalid",
                })),
            ));
        }
        let payload = super::webauthn_api::task_state_decision_signing_payload(
            task_id,
            &state,
            &current_state,
            current_requires_human,
            &current_updated_at,
            source_channel_id,
            source_message_id,
        );
        let assertion = super::webauthn_api::verify_human_approval_tx(
            &mut tx,
            company_id,
            &actor,
            body.webauthn_ceremony_id,
            body.webauthn_response.as_ref(),
            &payload,
        )
        .await?;
        if assertion.is_none() {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error":"channel completion requires a WebAuthn assertion",
                    "policy":"channel_task_decision_webauthn",
                })),
            ));
        }
        // The assertion authorizes releasing this exact human gate. Keep the
        // signed payload bound to the pre-approval snapshot (`requires_human`
        // is still true above), then clear the gate in this same transaction
        // before canonical terminal settlement revalidates the task. Clearing
        // it earlier would let an unverified channel request bypass HITL;
        // leaving it set makes every valid assertion fail the settlement gate.
        sqlx::query(
            "UPDATE tasks SET requires_human=FALSE, updated_at=NOW() WHERE company_id=$1 AND id=$2 AND requires_human=TRUE",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .map_err(task_db_err)?;
        channel_approval_payload = Some(payload);
        channel_webauthn_assertion = assertion;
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
    let terminal_transition = matches!(state.as_str(), "done" | "closed");
    // Close-evidence gate (hsm-doctrine-evidence-classes-0act): a task whose
    // `step_policy.close_evidence.require` lists evidence classes may not go
    // terminal until each listed class has a validated note. No policy set
    // means today's behaviour, unchanged. A malformed policy fails closed.
    if terminal_transition && !matches!(current_state.as_str(), "done" | "closed") {
        if let Some(missing) =
            super::task_evidence::close_evidence_missing_classes(&mut tx, company_id, task_id)
                .await
                .map_err(task_db_err)?
        {
            let _ = tx.rollback().await;
            emit_task_event(
                pool,
                task_id,
                company_id,
                "evidence_refused",
                &actor,
                json!({
                    "schema": "hsm.company_os.evidence_refusal.v1",
                    "code": "task_close_evidence_missing",
                    "phase": "terminal_transition",
                    "missing_classes": missing,
                    "proposed_state": state,
                }),
            )
            .await;
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "task close requires validated evidence notes for the listed classes",
                    "code": "task_close_evidence_missing",
                    "missing_classes": missing,
                })),
            ));
        }
    }
    // `execution_log::append_tx` allocates its per-task sequence by updating
    // `tasks.next_event_seq`. Once the constrained procedure has made the row
    // terminal, the runtime authority trigger correctly refuses any further
    // task-row UPDATE. Append terminal-transition evidence first, inside this
    // same transaction, so a later settlement refusal still rolls it back and
    // a successful settlement is the final task-row mutation.
    if terminal_transition && !matches!(current_state.as_str(), "done" | "closed") {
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
                "channel_approval_payload":channel_approval_payload,
                "webauthn":channel_webauthn_assertion
                    .as_ref()
                    .map(super::webauthn_api::assertion_receipt_evidence),
            }),
            &governance,
        )
        .await?;
        super::execution_log::append_tx(
            &mut tx,
            task_id,
            company_id,
            "state_change",
            &actor,
            json!({
                "from":current_state,
                "to":state,
                "reason":reason.clone(),
                "source_revision":source_revision,
            }),
        )
        .await
        .map_err(task_db_err)?;
    }
    if terminal_transition {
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
    } else if matches!(current_state.as_str(), "done" | "closed") {
        let refusal: Option<String> = if state == "open" {
            let token_hash = headers
                .get(PRINCIPAL_TOKEN_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(hash_principal_token)
                .ok_or_else(|| {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error":"authenticated owner/admin principal token required"})),
                    )
                })?;
            sqlx::query_scalar("SELECT public.company_runtime_reopen_task($1,$2,$3,$4,$5,$6,$7,$8)")
                .bind(company_id)
                .bind(task_id)
                .bind(&current_state)
                .bind(current_version)
                .bind(&actor)
                .bind(token_hash)
                .bind(reason.as_deref())
                .bind(source_revision)
                .fetch_one(&mut *tx)
                .await
                .map_err(task_db_err)?
        } else {
            Some("task_reopen_requires_open".to_string())
        };
        if let Some(code) = refusal {
            task_mutation_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                "task_state_change_refused",
                "task",
                &task_id.to_string(),
                json!({"code":code,"from":current_state,"to":state,"current_version":current_version}),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(task_db_err)?;
            let status = if code == "task_reopen_authority_required" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::CONFLICT
            };
            return Err((
                status,
                Json(
                    json!({"error":"task reopen refused","code":code,"current_state":current_state}),
                ),
            ));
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
    if state_changed && !terminal_transition {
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
                "channel_approval_payload":channel_approval_payload,
                "webauthn":channel_webauthn_assertion
                    .as_ref()
                    .map(super::webauthn_api::assertion_receipt_evidence),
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
    let aggregate_version: i64 = sqlx::query_scalar(
        r#"SELECT aggregate_version
             FROM company_task_state_events
            WHERE company_id=$1 AND task_id=$2
            ORDER BY aggregate_version DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(task_db_err)?;
    tx.commit().await.map_err(task_db_err)?;
    Ok(Json(json!({
        "task": t,
        "aggregate_version": aggregate_version,
        "idempotent": !state_changed
    })))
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
    assignment_mutation_guard_tx(&mut tx, company_id, &actor, &governance).await?;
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

    let rules: Vec<_> = rules
        .into_iter()
        .filter(|rule| {
            rule.trigger_state == parent.state.to_ascii_lowercase()
                && rule.title_pattern.as_ref().is_none_or(|pattern| {
                    parent
                        .title
                        .to_ascii_lowercase()
                        .contains(&pattern.to_ascii_lowercase())
                })
                && rule.owner_persona.as_ref().is_none_or(|owner| {
                    parent
                        .owner_persona
                        .as_deref()
                        .unwrap_or("")
                        .eq_ignore_ascii_case(owner)
                })
        })
        .collect();
    if !rules.is_empty() {
        let admission = async {
            assignment_mutation_guard_tx(&mut tx, company_id, &actor, &governance).await?;
            for rule in &rules {
                enforce_assignment_within_subtree_tx(
                    &mut tx,
                    company_id,
                    &actor,
                    Some(&rule.subagent_persona),
                    "subagent_persona",
                )
                .await?;
            }
            Ok::<(), ApiError>(())
        }
        .await;
        if let Err(mut refusal) = admission {
            let targets: Vec<_> = rules
                .iter()
                .map(|rule| rule.subagent_persona.clone())
                .collect();
            refusal.1 .0["route"] = json!("spawn_subagents");
            refusal.1 .0["target_personas"] = json!(targets);
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %task_id, %error, "spawn assignment refusal rollback failed");
            }
            if refusal.0.is_client_error() {
                super::http_worker::record_dispatch_refusal(
                    &st,
                    company_id,
                    task_id,
                    Some(actor),
                    hsm_agent_runtime::RuntimeSurface::Console,
                    refusal.0,
                    &refusal.1 .0,
                    None,
                )
                .await;
            }
            return Err(refusal);
        }
    }
    let mut created: Vec<TaskRow> = Vec::new();
    for r in rules {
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
            super::human_preferences::inherit_task_subject_tx(&mut tx, company_id, row.id, task_id)
                .await
                .map_err(task_db_err)?;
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
    assignment_mutation_guard_tx(&mut tx, company_id, &actor, &governance).await?;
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
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND role IN ('owner','admin') AND adapter_type IS NULL)",
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(task_db_err)?;
        if !privileged {
            let refusal = (
                StatusCode::FORBIDDEN,
                Json(
                    json!({"error":"only the handoff sender or an authenticated owner/admin may create a handoff"}),
                ),
            );
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %task_id, %error, "task handoff refusal rollback failed");
            }
            super::execution_log::append_fire_and_forget(
                pool,
                task_id,
                company_id,
                "dispatch_refused",
                &actor,
                json!({
                    "reason": "handoff_sender_or_owner_admin_required",
                    "http_status": StatusCode::FORBIDDEN.as_u16(),
                    "detail": refusal.1 .0.clone(),
                }),
            )
            .await;
            return Err(refusal);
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

/// RFC 2104 HMAC-SHA256 built directly on the `sha2` crate already used in
/// this module (the workspace has no separate `hmac` dependency to pull in).
/// A plain `SHA256(secret || message)` prefix construction is the classic
/// Merkle-Damgard length-extension anti-pattern for a keyed MAC; HMAC's
/// inner/outer padding avoids that weakness even though nothing here
/// currently extends a captured digest.
fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK_SIZE: usize = 64; // SHA-256 block size in bytes
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    format!("{:x}", outer.finalize())
}

fn sign_handoff_action(
    secret: &str,
    payload: &HandoffActionTokenPayload,
    decision: &str,
) -> Result<String, String> {
    let payload_json =
        serde_json::to_string(payload).map_err(|e| format!("serialize payload: {e}"))?;
    let message = format!("{payload_json}|{decision}");
    Ok(hmac_sha256_hex(secret.as_bytes(), message.as_bytes()))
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
mod governance_adoption_tests;
