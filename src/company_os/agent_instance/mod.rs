//! Agent instances: the shape of a long-lived company agent built from parts
//! Company OS already governs.
//!
//! An instance is an active `company_agents` row plus:
//! - an addressed `send(to, body)` (`instance:`, `agent:`, `run:`, `mcp:`,
//!   `email:`) over the durable agent channel and the approval ledger;
//! - a durable alarm (`company_agent_wakes`): inbound messages, schedule rules
//!   and the agent itself can wake it, and a wake becomes a task the canonical
//!   dispatcher runs;
//! - EVENT and JOURNAL read views over the ledgers it already writes;
//! - a git-backed workspace (`hsmii_home`) whose committed `schedule.yaml`
//!   compiles into wake rules, and whose governed writes are committed under
//!   the writer's name.
//!
//! Every mutating route owns its admission: it takes the company authority
//! lock and revalidates the principal inside the transaction that writes.

mod address;
pub(crate) mod git_workspace;
mod outbox;
mod schedule;
mod send;
mod views;
pub(crate) mod wakes;

#[cfg(test)]
mod tests;

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::{
    lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
};
use super::http_ops::require_company_read_principal_tx;
use super::no_db;
use super::work_package_governance::{SCOPE_CONNECTORS, SCOPE_TASKS, SCOPE_WORKSPACE_FILES};

pub(crate) use wakes::instance_tick;

use address::InstanceAddress;
use send::{SendError, SendInput};
use wakes::{active_agent_by_name_tx, enqueue_wake_tx, receipt_tx, NewWake};

type ApiError = (StatusCode, Json<Value>);

const MAX_ALARM_DELAY_SECS: i64 = 30 * 86_400;
const SEND_REFUSED_ACTION: &str = "agent_instance.send_refused";
const ALARM_REFUSED_ACTION: &str = "agent_instance.alarm_refused";

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/instance/send",
            post(post_send),
        )
        .route(
            "/api/company/companies/:company_id/instance/alarm",
            post(post_alarm),
        )
        .route(
            "/api/company/companies/:company_id/instance/agents/:agent/events",
            get(get_events),
        )
        .route(
            "/api/company/companies/:company_id/instance/agents/:agent/journal",
            get(get_journal),
        )
        .route(
            "/api/company/companies/:company_id/instance/outbox",
            get(get_outbox),
        )
        .route(
            "/api/company/companies/:company_id/instance/outbox/:outbox_id/claim",
            post(post_outbox_claim),
        )
        .route(
            "/api/company/companies/:company_id/instance/outbox/:outbox_id/sent",
            post(post_outbox_sent),
        )
        .route(
            "/api/company/companies/:company_id/instance/outbox/:outbox_id/failed",
            post(post_outbox_failed),
        )
        .route(
            "/api/company/companies/:company_id/instance/workspace/git",
            post(post_workspace_git),
        )
        .route(
            "/api/company/companies/:company_id/instance/workspace/schedule",
            get(get_workspace_schedule),
        )
}

fn db_err(error: sqlx::Error) -> ApiError {
    tracing::error!(target: "hsm.agent_instance", %error, "agent instance database operation failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "agent instance database operation failed" })),
    )
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn token_authenticated(governance: &Value) -> bool {
    governance.get("auth_mode").and_then(Value::as_str) == Some("principal_token")
}

/// An active, human-backed owner or admin, as the admission governance
/// projection describes the actor. Model-backed agents never qualify.
fn human_owner_or_admin(governance: &Value) -> bool {
    matches!(
        governance.pointer("/identity/role").and_then(Value::as_str),
        Some("owner" | "admin")
    ) && governance
        .pointer("/identity/status")
        .and_then(Value::as_str)
        == Some("active")
        && governance
            .pointer("/identity/model_backed")
            .and_then(Value::as_bool)
            == Some(false)
}

/// Write a refusal receipt after the refused transaction rolled back, so the
/// refusal is evidence even though nothing else committed. A failed receipt
/// never replaces the refusal itself.
async fn record_refusal(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject: &str,
    payload: Value,
) {
    let result: Result<(), sqlx::Error> = async {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
        receipt_tx(&mut tx, company_id, actor, action, subject, payload).await?;
        tx.commit().await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(target: "hsm.agent_instance", %company_id, %actor, %action, %error, "refusal receipt append failed");
    }
}

#[derive(Deserialize)]
struct SendBody {
    to: String,
    body: String,
    #[serde(default)]
    subject: Option<String>,
    idempotency_key: String,
}

async fn post_send(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SendBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (sender, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let refusal = |code: &str, message: &str| {
        json!({
            "schema": "company_os.agent_instance.send_refused.v1",
            "to": body.to.trim(),
            "reason_code": code,
            "message": message,
        })
    };
    let address = match InstanceAddress::parse(&body.to) {
        Ok(address) => address,
        Err(message) => {
            tx.rollback().await.map_err(db_err)?;
            record_refusal(
                pool,
                company_id,
                &sender,
                SEND_REFUSED_ACTION,
                body.to.trim(),
                refusal("invalid_address", &message),
            )
            .await;
            return Err(bad_request(message));
        }
    };
    let input = SendInput {
        sender: &sender,
        token_authenticated: token_authenticated(&governance),
        address: &address,
        body: &body.body,
        subject: body.subject.as_deref(),
        idempotency_key: &body.idempotency_key,
        now: Utc::now(),
    };
    match send::send_tx(&mut tx, company_id, &input).await {
        Ok(outcome) => {
            tx.commit().await.map_err(db_err)?;
            let status = match &outcome {
                send::SendOutcome::Delivered { deduplicated, .. } if !deduplicated => {
                    StatusCode::CREATED
                }
                send::SendOutcome::Delivered { .. } => StatusCode::OK,
                send::SendOutcome::ApprovalPending { .. } => StatusCode::PRECONDITION_REQUIRED,
                send::SendOutcome::ApprovalRejected { .. } => StatusCode::FORBIDDEN,
                send::SendOutcome::EmailQueued { .. } => StatusCode::ACCEPTED,
            };
            Ok((status, Json(outcome.to_json(&address))))
        }
        Err(SendError::Db(error)) => Err(db_err(error)),
        Err(SendError::Invalid(message)) => {
            tx.rollback().await.map_err(db_err)?;
            record_refusal(
                pool,
                company_id,
                &sender,
                SEND_REFUSED_ACTION,
                body.to.trim(),
                refusal("invalid_request", &message),
            )
            .await;
            Err(bad_request(message))
        }
        Err(SendError::Refused { code, message }) => {
            tx.rollback().await.map_err(db_err)?;
            record_refusal(
                pool,
                company_id,
                &sender,
                SEND_REFUSED_ACTION,
                body.to.trim(),
                refusal(code, &message),
            )
            .await;
            let status = if code == "principal_token_required" {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::CONFLICT
            };
            Err((
                status,
                Json(json!({ "error": message, "reason_code": code, "refused": true })),
            ))
        }
    }
}

/// Roll back a refused alarm, receipt the refusal, and build the response.
#[allow(clippy::too_many_arguments)]
async fn refuse_alarm(
    pool: &PgPool,
    tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    target: &str,
    status: StatusCode,
    code: &str,
    message: String,
) -> ApiError {
    if let Err(error) = tx.rollback().await {
        return db_err(error);
    }
    record_refusal(
        pool,
        company_id,
        actor,
        ALARM_REFUSED_ACTION,
        target,
        json!({
            "schema": "company_os.agent_instance.alarm_refused.v1",
            "agent": target,
            "reason_code": code,
            "message": message,
        }),
    )
    .await;
    (
        status,
        Json(json!({ "error": message, "reason_code": code, "refused": true })),
    )
}

#[derive(Deserialize)]
struct AlarmBody {
    reason: String,
    #[serde(default)]
    at: Option<DateTime<Utc>>,
    #[serde(default)]
    delay_secs: Option<i64>,
    #[serde(default)]
    idempotency_key: Option<String>,
    /// Another agent to wake; only a human owner or admin may set this.
    #[serde(default)]
    agent: Option<String>,
}

fn alarm_time(body: &AlarmBody, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    match (body.at, body.delay_secs) {
        (Some(_), Some(_)) => Err("give at or delay_secs, not both".into()),
        (Some(at), None) if at > now + Duration::seconds(MAX_ALARM_DELAY_SECS) => {
            Err("an alarm can be at most 30 days ahead".into())
        }
        (Some(at), None) => Ok(at),
        (None, Some(delay)) if (0..=MAX_ALARM_DELAY_SECS).contains(&delay) => {
            Ok(now + Duration::seconds(delay))
        }
        (None, Some(_)) => Err(format!(
            "delay_secs must be between 0 and {MAX_ALARM_DELAY_SECS}"
        )),
        (None, None) => Ok(now),
    }
}

async fn post_alarm(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<AlarmBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TASKS).await?;
    let now = Utc::now();
    let target = body
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(actor.as_str())
        .to_string();
    let for_other = target != actor;
    if for_other && !human_owner_or_admin(&governance) {
        return Err(refuse_alarm(
            pool,
            tx,
            company_id,
            &actor,
            &target,
            StatusCode::FORBIDDEN,
            "owner_or_admin_required",
            "only a human owner or admin may set another agent's alarm".into(),
        )
        .await);
    }
    let reason = body.reason.trim();
    if reason.is_empty() || reason.chars().count() > 4000 {
        return Err(refuse_alarm(
            pool,
            tx,
            company_id,
            &actor,
            &target,
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "reason must be 1-4000 chars".into(),
        )
        .await);
    }
    let wake_at = match alarm_time(&body, now) {
        Ok(wake_at) => wake_at,
        Err(message) => {
            return Err(refuse_alarm(
                pool,
                tx,
                company_id,
                &actor,
                &target,
                StatusCode::BAD_REQUEST,
                "invalid_request",
                message,
            )
            .await)
        }
    };
    let Some(agent) = active_agent_by_name_tx(&mut tx, company_id, &target)
        .await
        .map_err(db_err)?
    else {
        return Err(refuse_alarm(
            pool,
            tx,
            company_id,
            &actor,
            &target,
            StatusCode::CONFLICT,
            "addressee_not_found",
            format!("`{target}` is not an active agent of this company"),
        )
        .await);
    };
    let idempotency_key = format!(
        "alarm:{}",
        body.idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string())
    );
    let source = if for_other { "operator" } else { "self" };
    let (wake_id, fresh) = enqueue_wake_tx(
        &mut tx,
        company_id,
        &NewWake {
            agent_id: agent.id,
            wake_at,
            reason,
            source,
            source_ref: None,
            idempotency_key: &idempotency_key,
            created_by: &actor,
        },
    )
    .await
    .map_err(db_err)?;
    if fresh {
        receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "agent_instance.alarm_set",
            &wake_id.to_string(),
            json!({
                "schema": "company_os.agent_instance.alarm_set.v1",
                "wake_id": wake_id,
                "agent": agent.name,
                "wake_at": wake_at,
                "source": source,
            }),
        )
        .await
        .map_err(db_err)?;
    }
    tx.commit().await.map_err(db_err)?;
    Ok((
        if fresh {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "wake_id": wake_id,
            "agent": agent.name,
            "wake_at": wake_at,
            "source": source,
            "deduplicated": !fresh,
        })),
    ))
}

#[derive(Deserialize)]
struct ViewQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    before: Option<DateTime<Utc>>,
}

async fn resolve_agent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent: &str,
) -> Result<(Uuid, String), ApiError> {
    let row = sqlx::query(
        "SELECT id, name FROM company_agents WHERE company_id=$1 AND (id::text=$2 OR name=$2) LIMIT 1",
    )
    .bind(company_id)
    .bind(agent.trim())
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "agent not found in this company" })),
        )
    })?;
    Ok((row.get("id"), row.get("name")))
}

async fn view(
    st: ConsoleState,
    company_id: Uuid,
    agent: String,
    headers: HeaderMap,
    query: ViewQuery,
    journal: bool,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let (agent_id, agent_name) = resolve_agent_tx(&mut tx, company_id, &agent).await?;
    let before = query
        .before
        .unwrap_or_else(|| Utc::now() + Duration::seconds(1));
    let limit = views::clamp_limit(query.limit);
    let rows = if journal {
        views::journal_tx(&mut tx, company_id, agent_id, &agent_name, before, limit).await
    } else {
        views::events_tx(&mut tx, company_id, agent_id, &agent_name, before, limit).await
    }
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    let next_before = (rows.len() as i64 == limit)
        .then(|| rows.last().map(|row| row.at))
        .flatten();
    Ok(Json(json!({
        "agent": { "id": agent_id, "name": agent_name },
        "view": if journal { "journal" } else { "events" },
        "items": rows,
        "next_before": next_before,
    })))
}

async fn get_events(
    State(st): State<ConsoleState>,
    Path((company_id, agent)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<ViewQuery>,
) -> Result<Json<Value>, ApiError> {
    view(st, company_id, agent, headers, query, false).await
}

async fn get_journal(
    State(st): State<ConsoleState>,
    Path((company_id, agent)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Query(query): Query<ViewQuery>,
) -> Result<Json<Value>, ApiError> {
    view(st, company_id, agent, headers, query, true).await
}

#[derive(Deserialize)]
struct OutboxQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn get_outbox(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<OutboxQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let status = query.status.as_deref().unwrap_or("queued");
    if !matches!(status, "queued" | "claimed" | "sent" | "failed") {
        return Err(bad_request(
            "status must be queued, claimed, sent, or failed",
        ));
    }
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let rows = outbox::list_tx(&mut tx, company_id, status, views::clamp_limit(query.limit))
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({ "status": status, "items": rows })))
}

#[derive(Deserialize)]
struct ClaimBody {
    #[serde(default)]
    lease_secs: Option<i64>,
}

fn not_claimable(id: Uuid) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(
            json!({ "error": "outbox row is not in a state this worker can change", "outbox_id": id }),
        ),
    )
}

async fn post_outbox_claim(
    State(st): State<ConsoleState>,
    Path((company_id, outbox_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ClaimBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CONNECTORS).await?;
    let (worker, _) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_CONNECTORS).await?;
    let lease = body.lease_secs.unwrap_or(outbox::DEFAULT_LEASE_SECS);
    let row = outbox::claim_tx(&mut tx, company_id, outbox_id, &worker, lease)
        .await
        .map_err(db_err)?
        .ok_or_else(|| not_claimable(outbox_id))?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({ "claimed": true, "item": row })))
}

#[derive(Deserialize)]
struct SentBody {
    provider_message_id: String,
}

async fn post_outbox_sent(
    State(st): State<ConsoleState>,
    Path((company_id, outbox_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<SentBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let provider_message_id = body.provider_message_id.trim();
    if provider_message_id.is_empty() || provider_message_id.chars().count() > 500 {
        return Err(bad_request("provider_message_id must be 1-500 chars"));
    }
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CONNECTORS).await?;
    let (worker, _) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_CONNECTORS).await?;
    let row = outbox::mark_sent_tx(&mut tx, company_id, outbox_id, &worker, provider_message_id)
        .await
        .map_err(db_err)?
        .ok_or_else(|| not_claimable(outbox_id))?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({ "sent": true, "item": row })))
}

#[derive(Deserialize)]
struct FailedBody {
    failure: String,
    #[serde(default)]
    retry: bool,
}

async fn post_outbox_failed(
    State(st): State<ConsoleState>,
    Path((company_id, outbox_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<FailedBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CONNECTORS).await?;
    let (worker, _) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_CONNECTORS).await?;
    let row = outbox::mark_failed_tx(
        &mut tx,
        company_id,
        outbox_id,
        &worker,
        &body.failure,
        body.retry,
    )
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_claimable(outbox_id))?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(
        json!({ "failed": !body.retry, "requeued": body.retry, "item": row }),
    ))
}

async fn company_home_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Option<std::path::PathBuf>, sqlx::Error> {
    let home: Option<Option<String>> =
        sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id=$1")
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(home
        .flatten()
        .map(|home| home.trim().to_string())
        .filter(|home| !home.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|home| home.is_dir()))
}

/// Open the company workspace for git: initialise it (or reassert its push
/// policy) and report how to clone it. Owner or admin only.
async fn post_workspace_git(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_WORKSPACE_FILES).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_WORKSPACE_FILES)
            .await?;
    if !human_owner_or_admin(&governance) {
        tx.rollback().await.map_err(db_err)?;
        record_refusal(
            pool,
            company_id,
            &actor,
            "agent_instance.workspace_git_refused",
            &company_id.to_string(),
            json!({
                "schema": "company_os.agent_instance.workspace_git.v1",
                "reason_code": "owner_or_admin_required",
            }),
        )
        .await;
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({ "error": "only a human owner or admin may open the workspace for git", "refused": true }),
            ),
        ));
    }
    let Some(home) = company_home_tx(&mut tx, company_id).await.map_err(db_err)? else {
        return Err(bad_request(
            "company has no hsmii_home directory; set it on the company record",
        ));
    };
    let state = git_workspace::ensure_repo(&home, &actor).await.map_err(|error| {
        tracing::error!(target: "hsm.agent_instance", %company_id, %error, "workspace git init failed");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("workspace git failed: {error}") })),
        )
    })?;
    let receipt_id = receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "agent_instance.workspace_git_opened",
        &company_id.to_string(),
        json!({
            "schema": "company_os.agent_instance.workspace_git.v1",
            "created": state.created,
            "head": state.head,
            "push_policy": "updateInstead",
        }),
    )
    .await
    .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "created": state.created,
        "head": state.head,
        "clone": format!("git clone {}", home.display()),
        "push_policy": "updateInstead: a push updates the workspace when its working tree is clean",
        "schedule_file": schedule::SCHEDULE_FILE,
        "receipt_id": receipt_id,
    })))
}

async fn get_workspace_schedule(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(db_err)?;
    require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let state = sqlx::query(
        "SELECT source_blob, outcome, error, rule_count, compiled_at FROM company_workspace_schedule_state WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .map(|row| {
        json!({
            "source_blob": row.get::<Option<String>, _>("source_blob"),
            "outcome": row.get::<String, _>("outcome"),
            "error": row.get::<Option<String>, _>("error"),
            "rule_count": row.get::<i32, _>("rule_count"),
            "compiled_at": row.get::<DateTime<Utc>, _>("compiled_at"),
        })
    });
    let rules: Vec<Value> = sqlx::query(
        r#"SELECT r.rule_id, a.name AS agent, r.kind, r.spec, r.prompt, r.active,
                  r.last_fired_at, r.source_blob
           FROM company_agent_schedule_rules r
           JOIN company_agents a ON a.company_id=r.company_id AND a.id=r.company_agent_id
           WHERE r.company_id=$1 ORDER BY r.active DESC, r.rule_id"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?
    .into_iter()
    .map(|row| {
        json!({
            "id": row.get::<String, _>("rule_id"),
            "agent": row.get::<String, _>("agent"),
            "kind": row.get::<String, _>("kind"),
            "spec": row.get::<String, _>("spec"),
            "prompt": row.get::<String, _>("prompt"),
            "active": row.get::<bool, _>("active"),
            "last_fired_at": row.get::<Option<DateTime<Utc>>, _>("last_fired_at"),
            "source_blob": row.get::<String, _>("source_blob"),
        })
    })
    .collect();
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "file": schedule::SCHEDULE_FILE,
        "state": state,
        "rules": rules,
    })))
}
