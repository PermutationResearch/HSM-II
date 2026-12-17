//! Branch/fork/resume/rewind HTTP exposure for durable dialogue sidecars
//! (runtime program Task 9, bead hsm-durable-dialogue-storage-emn).
//!
//! The dialogue store keeps alternate reasoning branches first-class without
//! touching the canonical task ledger: rewind only moves the active leaf,
//! fork creates a new store with provenance, and materialization excludes
//! everything after the branch point. This module exposes those primitives
//! company/principal-scoped: session stores live under the company's
//! `hsmii_home` (`coder_sessions/<session>.dialogue`), every event carries
//! the company id and reads refuse a store whose recorded company does not
//! match the requested one, and every mutation (rewind/fork) is
//! principal-resolved and minted an `authored_*` governance receipt in the
//! same request.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

#[cfg(test)]
use hsm_core::dialogue_event::{DialogueEvent, DialogueEventPayload};
use hsm_core::dialogue_event::{DialogueEventId, ProviderRef};
use hsm_core::CompanyId;

use crate::console::ConsoleState;

use super::dialogue_store::DialogueStore;
use super::no_db;
use super::work_package_governance::{redact_text, resolve_principal_tx};

pub const REWIND_RECEIPT_ACTION: &str = "authored_dialogue_rewind";
pub const FORK_RECEIPT_ACTION: &str = "authored_dialogue_fork";
pub const INGEST_RECEIPT_ACTION: &str = "authored_dialogue_ingest";

/// Turn marker and error contract for the recoverable ingestion core.
/// A marker alone does not prove turn completion.
pub use super::dialogue_ingest::{DialogueStoreErrorShim, AGENT_CHAT_TURN_KIND};

const MAX_THREAD_WINDOW: usize = 200;
const DEFAULT_THREAD_WINDOW: usize = 50;

type DialogueSessionLock = AsyncMutex<()>;
type DialogueSessionLockKey = (Uuid, String);

fn dialogue_session_locks(
) -> &'static StdMutex<HashMap<DialogueSessionLockKey, Weak<DialogueSessionLock>>> {
    static LOCKS: OnceLock<StdMutex<HashMap<DialogueSessionLockKey, Weak<DialogueSessionLock>>>> =
        OnceLock::new();
    LOCKS.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn dialogue_session_lock(company_id: Uuid, session_id: &str) -> Arc<DialogueSessionLock> {
    let mut locks = dialogue_session_locks()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    locks.retain(|_, lock| lock.strong_count() > 0);
    let key = (company_id, session_id.to_string());
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(AsyncMutex::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

/// Serialize access to the actual dialogue-session filesystem resource.
///
/// The Company OS launcher supports one console supervisor tree, so a
/// process-local lock lets readers await writers without blocking a runtime
/// thread. The store also owns an OS lock before recovery. Forks pass source and
/// target; sorting and de-duplicating keys prevents inverted two-session lock
/// order. Cross-process store contention fails closed at the OS lock.
pub(crate) async fn lock_dialogue_sessions(
    company_id: Uuid,
    session_ids: &[&str],
) -> Vec<OwnedMutexGuard<()>> {
    let mut keys = session_ids
        .iter()
        .map(|session_id| (*session_id).to_string())
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys.dedup();
    let locks = keys
        .iter()
        .map(|session_id| dialogue_session_lock(company_id, session_id))
        .collect::<Vec<_>>();
    let mut guards = Vec::with_capacity(locks.len());
    for lock in locks {
        guards.push(lock.lock_owned().await);
    }
    guards
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/dialogue/sessions/:session_id/thread",
            get(get_thread),
        )
        .route(
            "/api/company/companies/:company_id/dialogue/sessions/:session_id/rewind",
            post(post_rewind),
        )
        .route(
            "/api/company/companies/:company_id/dialogue/sessions/:session_id/fork",
            post(post_fork),
        )
        .route(
            "/api/company/companies/:company_id/dialogue/sessions/:session_id/ingest",
            post(post_ingest),
        )
}

/// Scrub caller prose before the recoverable storage core sees it.
#[allow(clippy::too_many_arguments)]
pub fn ingest_agent_chat_turn(
    store: &mut DialogueStore,
    session_id: &str,
    company_id: CompanyId,
    turn_id: &str,
    title: &str,
    provider: &ProviderRef,
    operator_text: &str,
    assistant_text: Option<&str>,
    created_by: &str,
    now_ms: u64,
) -> Result<u32, DialogueStoreErrorShim> {
    let assistant = assistant_text.map(redact_text);
    super::dialogue_ingest::ingest_redacted_agent_chat_turn(
        store,
        session_id,
        company_id,
        turn_id,
        &redact_text(title),
        provider,
        &redact_text(operator_text),
        assistant.as_deref(),
        &redact_text(created_by),
        now_ms,
    )
}

#[derive(Deserialize)]
struct IngestBody {
    turn_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
    operator_text: String,
    #[serde(default)]
    assistant_text: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

struct IngestOutcome {
    appended: u32,
    event_count: usize,
    receipt_id: Option<Uuid>,
}

/// DB-backed company-scoped ingest: resolve the session store root from the
/// company's `hsmii_home`, enforce company scope on a populated store (create
/// the dir on the first turn), append the turn, and reconcile its receipt even
/// on a no-op retry. Extracted from the HTTP handler so the full
/// company-scoped path is `#[sqlx::test]`-coverable without a running server.
#[allow(clippy::too_many_arguments)]
async fn ingest_turn_db(
    pool: &PgPool,
    company_id: Uuid,
    session_id: &str,
    actor: &str,
    governance: Option<&Value>,
    turn_id: &str,
    title: &str,
    provider: &ProviderRef,
    operator_text: &str,
    assistant_text: Option<&str>,
    now_ms: u64,
) -> Result<IngestOutcome, ApiError> {
    let root = company_sessions_root(pool, company_id).await?;
    let dir = store_dir(&root, session_id);
    if !dir.is_dir() {
        std::fs::create_dir_all(&dir).map_err(|e| internal_msg(format!("store mkdir: {e}")))?;
    }

    let mut store =
        DialogueStore::open(&dir).map_err(|e| internal_msg(format!("store open: {e}")))?;
    if let Some(first) = store
        .load_events()
        .map_err(|e| internal_msg(e.to_string()))?
        .first()
    {
        if first.company_id.0 != company_id {
            return Err(conflict("dialogue session belongs to another company"));
        }
    }
    let appended = ingest_agent_chat_turn(
        &mut store,
        session_id,
        CompanyId(company_id),
        turn_id,
        title,
        provider,
        operator_text,
        assistant_text,
        actor,
        now_ms,
    )
    .map_err(|e| conflict(format!("ingest refused: {}", e.0)))?;
    let event_count = store.event_count();
    // Never retain filesystem ownership while awaiting a database receipt.
    drop(store);

    let receipt_id = Some(
        record_ingest_completion(
            pool,
            company_id,
            actor,
            governance,
            session_id,
            turn_id,
            json!({
                "schema": "company_os.dialogue_ingest.v1",
                "session_id": session_id,
                "turn_id": turn_id,
                "events_appended": appended,
            }),
        )
        .await?,
    );

    Ok(IngestOutcome {
        appended,
        event_count,
        receipt_id,
    })
}

async fn post_ingest(
    State(st): State<ConsoleState>,
    Path((company_id, session_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<IngestBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let session_id =
        safe_session_id(&session_id).ok_or_else(|| bad_request("invalid session id"))?;
    if body.turn_id.trim().is_empty() {
        return Err(bad_request("turn_id is required"));
    }
    if body.operator_text.trim().is_empty() {
        return Err(bad_request("operator_text is required"));
    }

    let _session_guards = lock_dialogue_sessions(company_id, &[session_id]).await;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (_, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "agent_chat",
    )
    .await?;
    let request_receipt_id = record_dialogue_intent_tx(
        &mut tx,
        company_id,
        &actor,
        Some(&governance),
        INGEST_RECEIPT_ACTION,
        session_id,
        body.turn_id.trim(),
        json!({
            "schema": "company_os.dialogue_ingest_requested.v1",
            "session_id": session_id,
            "turn_id": body.turn_id.trim(),
        }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let provider = ProviderRef {
        provider: body.provider.clone().unwrap_or_else(|| "agent_chat".into()),
        model: body.model.clone().unwrap_or_else(|| "unspecified".into()),
        credential_ref: None,
    };
    let outcome = ingest_turn_db(
        pool,
        company_id,
        session_id,
        &actor,
        Some(&governance),
        body.turn_id.trim(),
        body.title.as_deref().unwrap_or("AgentChat session"),
        &provider,
        &body.operator_text,
        body.assistant_text.as_deref(),
        ingest_timestamp_ms(),
    )
    .await?;

    Ok((
        if outcome.appended > 0 {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "session_id": session_id,
            "turn_id": body.turn_id.trim(),
            "events_appended": outcome.appended,
            "idempotent_noop": outcome.appended == 0,
            "event_count": outcome.event_count,
            "receipt_id": outcome.receipt_id,
            "request_receipt_id": request_receipt_id,
        })),
    ))
}

fn internal_msg(message: String) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": message })),
    )
}

/// Ingest event timestamps come from wall clock; kept in one place so tests
/// that need determinism call `ingest_agent_chat_turn` directly with a fixed
/// value instead.
fn ingest_timestamp_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) type ApiError = (StatusCode, Json<Value>);

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn not_found(message: impl Into<String>) -> ApiError {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": message.into() })),
    )
}

fn conflict(message: impl Into<String>) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": message.into() })),
    )
}

fn internal(message: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": message.to_string() })),
    )
}

/// Same shape the session manager accepts; rejects traversal outright.
pub(crate) fn safe_session_id(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let ok = !trimmed.is_empty()
        && trimmed.len() <= 96
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then_some(trimmed)
}

pub(crate) async fn company_sessions_root(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<PathBuf, ApiError> {
    let home: Option<String> =
        sqlx::query_scalar(r#"SELECT hsmii_home FROM companies WHERE id = $1"#)
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(internal)?;
    let home = home.ok_or_else(|| not_found("company not found"))?;
    Ok(FsPath::new(&home).join("coder_sessions"))
}

pub(crate) fn store_dir(root: &FsPath, session_id: &str) -> PathBuf {
    root.join(format!("{session_id}.dialogue"))
}

/// Open a session's dialogue store and enforce the company scope recorded on
/// its events. An empty or missing store is Not Found; a store recorded under
/// a different company is a conflict, never silently served.
pub(crate) fn open_scoped_store(
    root: &FsPath,
    session_id: &str,
    company_id: Uuid,
) -> Result<DialogueStore, ApiError> {
    let dir = store_dir(root, session_id);
    if !dir.is_dir() {
        return Err(not_found(format!(
            "no dialogue sidecar for session {session_id}"
        )));
    }
    let store = DialogueStore::open(&dir).map_err(|e| internal(format!("store open: {e}")))?;
    let events = store
        .load_events()
        .map_err(|e| internal(format!("store read: {e}")))?;
    let Some(first) = events.first() else {
        return Err(not_found(format!(
            "dialogue sidecar for session {session_id} has no events"
        )));
    };
    if first.company_id.0 != company_id {
        return Err(conflict(format!(
            "session {session_id} belongs to company {}, not {company_id}",
            first.company_id.0
        )));
    }
    Ok(store)
}

fn parse_event_id(raw: &str) -> Result<DialogueEventId, ApiError> {
    Uuid::parse_str(raw.trim())
        .map(DialogueEventId)
        .map_err(|_| bad_request("event_id must be a UUID"))
}

async fn record_receipt(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    governance: Option<&Value>,
    action: &str,
    session_id: &str,
    payload: Value,
) -> Result<Uuid, ApiError> {
    let payload = match governance {
        Some(governance) => super::work_package_governance::with_governance(payload, governance),
        None => payload,
    };
    sqlx::query_scalar(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, $3, 'dialogue_session', $4, $5, 'info')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(session_id)
    .bind(sqlx::types::Json(payload))
    .fetch_one(pool)
    .await
    .map_err(internal)
}

/// Receipt reconciliation owns a database lock separate from the filesystem
/// lease. Retention hides rows from the public view, so dedupe reads the stored
/// ledger; it must never mint a replacement for an old retained-out receipt.
async fn record_ingest_completion(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
    governance: Option<&Value>,
    session_id: &str,
    turn_id: &str,
    payload: Value,
) -> Result<Uuid, ApiError> {
    let payload = match governance {
        Some(governance) => super::work_package_governance::with_governance(payload, governance),
        None => payload,
    };
    company_os_core::dialogue_receipts::reconcile_ingest(
        pool, company_id, actor, session_id, turn_id, payload,
    )
    .await
    .map_err(internal)
}

/// Persist an authenticated intent before a filesystem-backed dialogue
/// mutation begins.  The sidecar cannot share PostgreSQL's transaction, so the
/// request receipt is the durable handoff: a failed sidecar leaves no success
/// receipt, while a response-loss retry can find the same idempotent intent.
/// The success receipt is appended by `record_receipt` after the sidecar write.
async fn record_dialogue_intent_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: Option<&Value>,
    action: &str,
    session_id: &str,
    operation_id: &str,
    payload: Value,
) -> Result<Uuid, ApiError> {
    let requested_action = format!("{action}_requested");
    let payload = match governance {
        Some(governance) => super::work_package_governance::with_governance(payload, governance),
        None => payload,
    };
    let existing: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id
             FROM governance_events
            WHERE company_id=$1
              AND action=$2
              AND subject_type='dialogue_session'
              AND subject_id=$3
              AND payload->>'operation_id'=$4
            ORDER BY created_at DESC, id DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&requested_action)
    .bind(session_id)
    .bind(operation_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?;
    if let Some(existing) = existing {
        return Ok(existing);
    }

    let receipt_id = Uuid::new_v4();
    let mut payload = payload;
    if let Some(object) = payload.as_object_mut() {
        object.insert("operation_id".to_owned(), json!(operation_id));
    }
    sqlx::query(
        r#"INSERT INTO governance_events
               (id, company_id, actor, action, subject_type, subject_id,
                payload, severity, origin)
           VALUES ($1, $2, $3, $4, 'dialogue_session', $5, $6, 'info', 'system')"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(actor)
    .bind(requested_action)
    .bind(session_id)
    .bind(sqlx::types::Json(payload))
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(receipt_id)
}

#[derive(Deserialize)]
struct ThreadQuery {
    #[serde(default)]
    limit: Option<usize>,
}

fn materialize_thread_window(
    root: &FsPath,
    company_id: Uuid,
    session_id: &str,
    limit: usize,
) -> Result<Value, ApiError> {
    let store = open_scoped_store(root, session_id, company_id)?;
    let active = store
        .materialize()
        .map_err(|e| internal(format!("materialize: {e}")))?;
    let window: Vec<_> = active
        .iter()
        .skip(
            active
                .len()
                .saturating_sub(limit.clamp(1, MAX_THREAD_WINDOW)),
        )
        .collect();
    Ok(json!({
        "schema": "company_os.dialogue_thread.v1",
        "session_id": session_id,
        "company_id": company_id,
        "event_count": store.event_count(),
        "active_branch_len": active.len(),
        "active_leaf_id": store
            .active_leaf_id()
            .map_err(|e| internal(format!("active leaf: {e}")))?,
        "fork_provenance": store.fork_provenance(),
        "window": window,
    }))
}

/// Host-owned extension dialogue read. The extension supplies only the
/// bounded window size; its active session id comes from the embedding host.
/// This reuses the exact company-scope, traversal, active-branch, and bounded
/// materialization contract used by the HTTP dialogue surface.
pub(crate) async fn read_extension_session_window(
    pool: &PgPool,
    company_id: Uuid,
    host_session_id: &str,
    recent_turns: usize,
) -> Result<Value, String> {
    let session_id = safe_session_id(host_session_id)
        .ok_or_else(|| "host dialogue session id is invalid".to_string())?;
    let _session_guards = lock_dialogue_sessions(company_id, &[session_id]).await;
    let root = company_sessions_root(pool, company_id)
        .await
        .map_err(|error| error.1 .0.to_string())?;
    materialize_thread_window(&root, company_id, session_id, recent_turns)
        .map_err(|error| error.1 .0.to_string())
}

/// Thread summary + the most recent bounded turns of the ACTIVE branch, in
/// chronological order (Task 9 read contract). Materialization excludes all
/// state after the branch point by construction.
async fn get_thread(
    State(st): State<ConsoleState>,
    Path((company_id, session_id)): Path<(Uuid, String)>,
    Query(query): Query<ThreadQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let session_id =
        safe_session_id(&session_id).ok_or_else(|| bad_request("invalid session id"))?;
    let root = company_sessions_root(pool, company_id).await?;
    let _session_guards = lock_dialogue_sessions(company_id, &[session_id]).await;
    let limit = query
        .limit
        .unwrap_or(DEFAULT_THREAD_WINDOW)
        .clamp(1, MAX_THREAD_WINDOW);
    Ok(Json(materialize_thread_window(
        &root, company_id, session_id, limit,
    )?))
}

#[derive(Deserialize)]
struct RewindBody {
    event_id: String,
    #[serde(default)]
    actor: Option<String>,
}

/// Move the active leaf to an earlier committed event. Nothing is deleted:
/// the abandoned branch stays in the store and the canonical task ledger is
/// untouched — only the leaf pointer changes.
async fn post_rewind(
    State(st): State<ConsoleState>,
    Path((company_id, session_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RewindBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let session_id =
        safe_session_id(&session_id).ok_or_else(|| bad_request("invalid session id"))?;
    let event_id = parse_event_id(&body.event_id)?;

    let _session_guards = lock_dialogue_sessions(company_id, &[session_id]).await;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (_, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    let request_receipt_id = record_dialogue_intent_tx(
        &mut tx,
        company_id,
        &actor,
        Some(&governance),
        REWIND_RECEIPT_ACTION,
        session_id,
        &event_id.0.to_string(),
        json!({
            "schema": "company_os.dialogue_rewind_requested.v1",
            "session_id": session_id,
            "rewound_to": event_id,
        }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let root = company_sessions_root(pool, company_id).await?;
    let mut store = open_scoped_store(&root, session_id, company_id)?;
    store
        .rewind_to(event_id)
        .map_err(|e| conflict(format!("rewind refused: {e}")))?;
    let active_leaf = store
        .active_leaf_id()
        .map_err(|e| internal(format!("active leaf: {e}")))?;

    let receipt_id = record_receipt(
        pool,
        company_id,
        &actor,
        Some(&governance),
        REWIND_RECEIPT_ACTION,
        session_id,
        json!({
            "schema": "company_os.dialogue_rewind.v1",
            "session_id": session_id,
            "rewound_to": event_id,
        }),
    )
    .await?;

    Ok(Json(json!({
        "rewound_to": event_id,
        "active_leaf_id": active_leaf,
        "receipt_id": receipt_id,
        "request_receipt_id": request_receipt_id,
    })))
}

#[derive(Deserialize)]
struct ForkBody {
    event_id: String,
    new_session_id: String,
    #[serde(default)]
    actor: Option<String>,
}

/// Fork the thread at a committed event into a fresh store (new session id)
/// carrying provenance. The source store is untouched.
async fn post_fork(
    State(st): State<ConsoleState>,
    Path((company_id, session_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ForkBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let session_id =
        safe_session_id(&session_id).ok_or_else(|| bad_request("invalid session id"))?;
    let new_session_id = safe_session_id(&body.new_session_id)
        .ok_or_else(|| bad_request("invalid new_session_id"))?;
    if new_session_id == session_id {
        return Err(bad_request("fork target must be a different session id"));
    }
    let event_id = parse_event_id(&body.event_id)?;

    let _session_guards = lock_dialogue_sessions(company_id, &[session_id, new_session_id]).await;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (_, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    let fork_operation_id = format!("{new_session_id}:{}", event_id.0);
    let request_receipt_id = record_dialogue_intent_tx(
        &mut tx,
        company_id,
        &actor,
        Some(&governance),
        FORK_RECEIPT_ACTION,
        session_id,
        &fork_operation_id,
        json!({
            "schema": "company_os.dialogue_fork_requested.v1",
            "source_session_id": session_id,
            "new_session_id": new_session_id,
            "forked_at": event_id,
        }),
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let root = company_sessions_root(pool, company_id).await?;
    let store = open_scoped_store(&root, session_id, company_id)?;
    let target = store_dir(&root, new_session_id);
    if target.exists() {
        return Err(conflict(format!(
            "session {new_session_id} already has a dialogue store"
        )));
    }
    let fork = store
        .fork_to(&target, event_id)
        .map_err(|e| conflict(format!("fork refused: {e}")))?;

    let receipt_id = record_receipt(
        pool,
        company_id,
        &actor,
        Some(&governance),
        FORK_RECEIPT_ACTION,
        session_id,
        json!({
            "schema": "company_os.dialogue_fork.v1",
            "source_session_id": session_id,
            "new_session_id": new_session_id,
            "forked_at": event_id,
            "fork_event_count": fork.event_count(),
        }),
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "new_session_id": new_session_id,
            "forked_at": event_id,
            "fork_event_count": fork.event_count(),
            "fork_provenance": fork.fork_provenance(),
            "receipt_id": receipt_id,
            "request_receipt_id": request_receipt_id,
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> ProviderRef {
        ProviderRef {
            provider: "openrouter".into(),
            model: "test-model".into(),
            credential_ref: None,
        }
    }

    fn seeded_store(dir: &FsPath, company: Uuid, turns: usize) -> Vec<DialogueEventId> {
        let mut store = DialogueStore::open(dir).expect("open");
        let thread = hsm_core::dialogue_event::ThreadId(Uuid::new_v4());
        let mut parent: Option<DialogueEventId> = None;
        let mut ids = Vec::new();
        for i in 0..turns {
            let event = DialogueEvent::new(
                DialogueEventId(Uuid::new_v4()),
                parent,
                (i as u64) + 1,
                1_700_000_000_000 + i as u64,
                CompanyId(company),
                thread,
                DialogueEventPayload::UserMessage {
                    text: format!("turn {i}"),
                },
            );
            parent = Some(event.event_id);
            ids.push(event.event_id);
            store.append(&event).expect("append");
        }
        ids
    }

    #[test]
    fn scoped_open_rejects_foreign_company_and_missing_stores() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path();
        let company = Uuid::new_v4();
        let other = Uuid::new_v4();
        let dir = store_dir(root, "sess-a");
        std::fs::create_dir_all(&dir).expect("mkdir");
        seeded_store(&dir, company, 3);

        assert!(open_scoped_store(root, "sess-a", company).is_ok());
        let foreign = open_scoped_store(root, "sess-a", other).expect_err("foreign company");
        assert_eq!(foreign.0, StatusCode::CONFLICT);
        let missing = open_scoped_store(root, "sess-b", company).expect_err("missing");
        assert_eq!(missing.0, StatusCode::NOT_FOUND);
    }

    #[test]
    fn session_id_validation_rejects_traversal() {
        assert!(safe_session_id("ok-session_1").is_some());
        assert!(safe_session_id("../escape").is_none());
        assert!(safe_session_id("a/b").is_none());
        assert!(safe_session_id("").is_none());
        assert!(safe_session_id(&"x".repeat(200)).is_none());
    }

    #[tokio::test]
    async fn session_mutation_locks_serialize_exact_resource_only() {
        let company = Uuid::new_v4();
        let other_company = Uuid::new_v4();
        let held_ids = ["session-a"];
        let held = lock_dialogue_sessions(company, &held_ids).await;

        let same_ids = ["session-a"];
        let mut same = Box::pin(lock_dialogue_sessions(company, &same_ids));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut same)
                .await
                .is_err(),
            "the same company/session resource must serialize"
        );

        let distinct_ids = ["session-b"];
        let distinct = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            lock_dialogue_sessions(company, &distinct_ids),
        )
        .await
        .expect("unrelated sessions must not contend");
        drop(distinct);

        let foreign = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            lock_dialogue_sessions(other_company, &same_ids),
        )
        .await
        .expect("the same session id in another company must not contend");
        drop(foreign);

        drop(held);
        let acquired = tokio::time::timeout(std::time::Duration::from_secs(1), same)
            .await
            .expect("same-session waiter must proceed after release");
        drop(acquired);
    }

    #[test]
    fn fork_via_module_paths_preserves_prefix_and_provenance() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path();
        let company = Uuid::new_v4();
        let dir = store_dir(root, "src");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let ids = seeded_store(&dir, company, 4);

        let store = open_scoped_store(root, "src", company).expect("open");
        let fork = store
            .fork_to(&store_dir(root, "fork"), ids[1])
            .expect("fork");
        assert_eq!(fork.event_count(), 2, "prefix root..fork point only");
        assert!(fork.fork_provenance().is_some());

        // Source unchanged; fork target now refuses a second fork onto it.
        assert_eq!(store.event_count(), 4);
        assert!(store.fork_to(&store_dir(root, "fork"), ids[0]).is_err());
    }

    #[test]
    fn ingest_opens_thread_then_chains_turns_with_monotonic_sequence() {
        let tmp = tempfile::tempdir().expect("tmp");
        let company = Uuid::new_v4();
        let dir = store_dir(tmp.path(), "chat-a");
        std::fs::create_dir_all(&dir).expect("mkdir");

        // First turn: Header + turn marker + user + assistant = 4 events.
        let mut store = DialogueStore::open(&dir).expect("open");
        let n1 = ingest_agent_chat_turn(
            &mut store,
            "chat-a",
            CompanyId(company),
            "t1",
            "My chat",
            &provider(),
            "hello",
            Some("hi there"),
            "operator",
            1_700_000_000_000,
        )
        .expect("turn 1");
        assert_eq!(n1, 4);

        // Second turn (no assistant reply): marker + user = 2 events.
        drop(store);
        let mut store = DialogueStore::open(&dir).expect("reopen");
        let n2 = ingest_agent_chat_turn(
            &mut store,
            "chat-a",
            CompanyId(company),
            "t2",
            "My chat",
            &provider(),
            "still there?",
            None,
            "operator",
            1_700_000_001_000,
        )
        .expect("turn 2");
        assert_eq!(n2, 2);
        drop(store);

        let events = DialogueStore::open(&dir)
            .expect("final")
            .load_events()
            .expect("events");
        assert_eq!(events.len(), 6);
        assert_eq!(events.first().unwrap().payload.kind(), "header");
        // Sequences are strictly monotonic across turns/reopens.
        let seqs: Vec<u64> = events.iter().map(|e| e.sequence).collect();
        assert_eq!(seqs, vec![0, 1, 2, 3, 4, 5]);
        // Active branch materializes chronologically for a bounded read.
        let text: Vec<&str> = events
            .iter()
            .filter_map(|e| match &e.payload {
                DialogueEventPayload::UserMessage { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, vec!["hello", "still there?"]);
    }

    #[test]
    fn ingest_is_idempotent_by_turn_id() {
        let tmp = tempfile::tempdir().expect("tmp");
        let company = Uuid::new_v4();
        let dir = store_dir(tmp.path(), "chat-b");
        std::fs::create_dir_all(&dir).expect("mkdir");

        let mut store = DialogueStore::open(&dir).expect("open");
        ingest_agent_chat_turn(
            &mut store,
            "chat-b",
            CompanyId(company),
            "dup",
            "t",
            &provider(),
            "once",
            Some("reply"),
            "operator",
            1_700_000_000_000,
        )
        .expect("first");
        let before = store.event_count();
        drop(store);

        // Same turn_id (e.g. a stream retry) appends nothing.
        let mut store = DialogueStore::open(&dir).expect("reopen");
        let n = ingest_agent_chat_turn(
            &mut store,
            "chat-b",
            CompanyId(company),
            "dup",
            "t",
            &provider(),
            "once",
            Some("reply"),
            "operator",
            1_700_000_002_000,
        )
        .expect("retry");
        assert_eq!(n, 0, "duplicate turn_id must be a no-op");
        drop(store);
        assert_eq!(DialogueStore::open(&dir).expect("r2").event_count(), before);
    }

    #[test]
    fn ingest_scrubs_credentials_and_never_serializes_provider_secret() {
        let tmp = tempfile::tempdir().expect("tmp");
        let company = Uuid::new_v4();
        let dir = store_dir(tmp.path(), "chat-c");
        std::fs::create_dir_all(&dir).expect("mkdir");

        let mut provider = provider();
        // Even if a caller smuggled a credential ref, ingest must drop it.
        provider.credential_ref = Some(hsm_core::dialogue_event::CredentialRef {
            vault_key: "vault://secret".into(),
        });

        let mut store = DialogueStore::open(&dir).expect("open");
        ingest_agent_chat_turn(
            &mut store,
            "chat-c",
            CompanyId(company),
            "t1",
            "t",
            &provider,
            "my key is sk-ABCDEF0123456789ABCDEF0123456789",
            None,
            "operator",
            1_700_000_000_000,
        )
        .expect("turn");

        let raw = std::fs::read_to_string(dir.join("segment-00000000.ndjson"))
            .or_else(|_| {
                // Segment naming is internal; scan the dir for any ndjson.
                let entry = std::fs::read_dir(&dir)
                    .unwrap()
                    .filter_map(Result::ok)
                    .find(|e| e.path().extension().map(|x| x == "ndjson").unwrap_or(false))
                    .expect("a segment file");
                std::fs::read_to_string(entry.path())
            })
            .expect("segment content");
        assert!(
            !raw.contains("sk-ABCDEF0123456789"),
            "operator secret must be scrubbed"
        );
        assert!(
            !raw.contains("vault://secret"),
            "provider credential ref must never be serialized"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn admitted_dialogue_mutations_bind_verified_identity_and_receipts(pool: sqlx::PgPool) {
        let home = tempfile::tempdir().expect("home");
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Dialogue Admission Co', $2, '{}') RETURNING id"#,
        )
        .bind(format!("dialogue-admission-{}", Uuid::new_v4()))
        .bind(home.path().to_string_lossy().to_string())
        .fetch_one(&pool)
        .await
        .expect("company");
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
                .await
                .expect("owner principal");
        let token = bootstrap["principal_token"]
            .as_str()
            .expect("principal token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("token header"),
        );
        headers.insert(
            super::super::http_api::PRINCIPAL_COMPANY_HEADER,
            company_id.to_string().parse().expect("company header"),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "owner".to_string(),
            platform_authority: false,
        };
        let state = ConsoleState::new(home.path().to_path_buf(), Some(pool.clone()));

        let forged = post_ingest(
            State(state.clone()),
            Path((company_id, "session-a".to_string())),
            headers.clone(),
            Extension(admission.clone()),
            Json(IngestBody {
                turn_id: "forged".to_string(),
                title: None,
                provider: None,
                model: None,
                operator_text: "must not land".to_string(),
                assistant_text: None,
                actor: Some("forged-admin".to_string()),
            }),
        )
        .await
        .expect_err("a body actor cannot replace the admitted principal");
        assert_eq!(forged.0, StatusCode::FORBIDDEN);

        sqlx::raw_sql(
            r#"CREATE FUNCTION public.dialogue_api_ingest_test_fail() RETURNS trigger
               LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action='authored_dialogue_ingest' THEN
                   RAISE EXCEPTION 'injected completion receipt failure';
                 END IF;
                 RETURN NEW;
               END $$;
               CREATE TRIGGER dialogue_api_ingest_test_fail
                 BEFORE INSERT ON public.governance_events_stored
                 FOR EACH ROW EXECUTE FUNCTION public.dialogue_api_ingest_test_fail();"#,
        )
        .execute(&pool)
        .await
        .expect("inject completion receipt failure");

        let make_ingest_body = || {
            Json(IngestBody {
                turn_id: "turn-1".to_string(),
                title: Some("admitted".to_string()),
                provider: None,
                model: None,
                operator_text: "hello".to_string(),
                assistant_text: Some("hi".to_string()),
                actor: None,
            })
        };
        let failed_ingest = post_ingest(
            State(state.clone()),
            Path((company_id, "session-a".to_string())),
            headers.clone(),
            Extension(admission.clone()),
            make_ingest_body(),
        )
        .await
        .expect_err("failed completion receipt must not report a successful turn");
        assert_eq!(failed_ingest.0, StatusCode::INTERNAL_SERVER_ERROR);

        sqlx::raw_sql(
            "DROP TRIGGER dialogue_api_ingest_test_fail ON public.governance_events_stored; \
             DROP FUNCTION public.dialogue_api_ingest_test_fail();",
        )
        .execute(&pool)
        .await
        .expect("remove injected failure");

        let request_receipt_id: Uuid = sqlx::query_scalar(
            r#"SELECT id FROM governance_events
               WHERE company_id=$1 AND action='authored_dialogue_ingest_requested'
                 AND subject_type='dialogue_session' AND subject_id='session-a'
                 AND payload->>'operation_id'='turn-1'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("persisted request receipt");
        let (status, retry) = post_ingest(
            State(state.clone()),
            Path((company_id, "session-a".to_string())),
            headers.clone(),
            Extension(admission.clone()),
            make_ingest_body(),
        )
        .await
        .expect("retry repairs the missing completion receipt");
        assert_eq!(status, StatusCode::OK);
        assert_eq!(retry.0["idempotent_noop"], true);
        assert_eq!(retry.0["events_appended"], 0);
        assert_eq!(retry.0["request_receipt_id"], json!(request_receipt_id));
        let completion_receipt_id: Uuid = sqlx::query_scalar(
            r#"SELECT id FROM governance_events
               WHERE company_id=$1 AND action='authored_dialogue_ingest'
                 AND subject_type='dialogue_session' AND subject_id='session-a'
                 AND payload->>'turn_id'='turn-1'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("repaired completion receipt");
        assert_eq!(retry.0["receipt_id"], json!(completion_receipt_id));

        let conflicting_ingest = post_ingest(
            State(state.clone()),
            Path((company_id, "session-a".to_string())),
            headers.clone(),
            Extension(admission.clone()),
            Json(IngestBody {
                turn_id: "turn-1".to_string(),
                title: Some("admitted".to_string()),
                provider: None,
                model: None,
                operator_text: "conflicting payload".to_string(),
                assistant_text: Some("hi".to_string()),
                actor: None,
            }),
        )
        .await
        .expect_err("an idempotency-key collision cannot change an ingested turn");
        assert_eq!(conflicting_ingest.0, StatusCode::CONFLICT);

        let root = company_sessions_root(&pool, company_id)
            .await
            .expect("sessions root");
        let events = open_scoped_store(&root, "session-a", company_id)
            .expect("source store")
            .load_events()
            .expect("events");
        assert_eq!(events.len(), 4, "retry must not duplicate dialogue frames");
        let event_id = events[1].event_id;

        let _ = post_rewind(
            State(state.clone()),
            Path((company_id, "session-a".to_string())),
            headers.clone(),
            Extension(admission.clone()),
            Json(RewindBody {
                event_id: event_id.0.to_string(),
                actor: None,
            }),
        )
        .await
        .expect("admitted rewind");
        let _ = post_fork(
            State(state),
            Path((company_id, "session-a".to_string())),
            headers,
            Extension(admission),
            Json(ForkBody {
                event_id: event_id.0.to_string(),
                new_session_id: "session-b".to_string(),
                actor: None,
            }),
        )
        .await
        .expect("admitted fork");

        let (receipts, actors_verified, governance_verified): (i64, bool, bool) = sqlx::query_as(
            r#"SELECT COUNT(*),
                          COALESCE(bool_and(actor='owner'), false),
                          COALESCE(bool_and(
                            payload->'governance'->>'auth_mode'='principal_token'
                            AND payload->'governance'->>'authenticated_principal'=actor
                          ), false)
                   FROM governance_events
                   WHERE company_id=$1
                     AND action = ANY($2::text[])"#,
        )
        .bind(company_id)
        .bind(vec![
            INGEST_RECEIPT_ACTION,
            REWIND_RECEIPT_ACTION,
            FORK_RECEIPT_ACTION,
        ])
        .fetch_one(&pool)
        .await
        .expect("dialogue receipts");
        assert_eq!(receipts, 3);
        assert!(actors_verified);
        assert!(governance_verified);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_scoped_ingest_round_trips_via_hsmii_home(pool: sqlx::PgPool) {
        let home = std::env::temp_dir().join(format!("hsm-dialogue-ingest-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&home).expect("home");
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Dialogue Ingest Co', $2, '{}')
               RETURNING id"#,
        )
        .bind(format!("dialogue-ingest-{}", Uuid::new_v4()))
        .bind(home.to_string_lossy().to_string())
        .fetch_one(&pool)
        .await
        .expect("company");

        let provider = provider();
        // First turn: creates the store under hsmii_home/coder_sessions and
        // writes a receipt.
        let out = ingest_turn_db(
            &pool,
            company_id,
            "chat-x",
            "agent_chat",
            None,
            "t1",
            "AgentChat: ops",
            &provider,
            "hello",
            Some("hi"),
            1_700_000_000_000,
        )
        .await
        .expect("turn 1");
        assert_eq!(out.appended, 4);
        assert!(out.receipt_id.is_some());
        assert_eq!(out.event_count, 4);

        // Idempotent retry writes nothing and returns the existing receipt.
        let dup = ingest_turn_db(
            &pool,
            company_id,
            "chat-x",
            "agent_chat",
            None,
            "t1",
            "AgentChat: ops",
            &provider,
            "hello",
            Some("hi"),
            1_700_000_001_000,
        )
        .await
        .expect("retry");
        assert_eq!(dup.appended, 0);
        assert_eq!(dup.receipt_id, out.receipt_id);

        // Second, distinct turn chains on.
        let out2 = ingest_turn_db(
            &pool,
            company_id,
            "chat-x",
            "agent_chat",
            None,
            "t2",
            "AgentChat: ops",
            &provider,
            "more",
            None,
            1_700_000_002_000,
        )
        .await
        .expect("turn 2");
        assert_eq!(out2.appended, 2);
        assert_eq!(out2.event_count, 6);

        // The ingested store is readable via the same company-scoped path the
        // thread/fork endpoints use, and foreign companies are rejected.
        let root = company_sessions_root(&pool, company_id)
            .await
            .expect("root");
        let store = open_scoped_store(&root, "chat-x", company_id).expect("scoped");
        assert_eq!(store.event_count(), 6);
        drop(store);
        let foreign = open_scoped_store(&root, "chat-x", Uuid::new_v4());
        assert_eq!(foreign.expect_err("foreign").0, StatusCode::CONFLICT);

        // Exactly two ingest receipts (turn 1 + turn 2; the retry minted none).
        let receipts: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM governance_events WHERE company_id = $1 AND action = $2"#,
        )
        .bind(company_id)
        .bind(INGEST_RECEIPT_ACTION)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(receipts, 2);

        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn ingest_output_is_thread_and_fork_able() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path();
        let company = Uuid::new_v4();
        let dir = store_dir(root, "chat-d");
        std::fs::create_dir_all(&dir).expect("mkdir");

        let mut store = DialogueStore::open(&dir).expect("open");
        ingest_agent_chat_turn(
            &mut store,
            "chat-d",
            CompanyId(company),
            "t1",
            "t",
            &provider(),
            "a",
            Some("b"),
            "operator",
            1_700_000_000_000,
        )
        .expect("t1");
        drop(store);
        let mut store = DialogueStore::open(&dir).expect("reopen");
        ingest_agent_chat_turn(
            &mut store,
            "chat-d",
            CompanyId(company),
            "t2",
            "t",
            &provider(),
            "c",
            Some("d"),
            "operator",
            1_700_000_001_000,
        )
        .expect("t2");

        // The ingested store is scope-checkable and branchable via Task 9 paths.
        drop(store);
        let scoped = open_scoped_store(root, "chat-d", company).expect("scoped open");
        let events = scoped.load_events().expect("events");
        let fork_point = events[3].event_id;
        let fork = scoped
            .fork_to(&store_dir(root, "chat-d-fork"), fork_point)
            .expect("fork");
        assert!(fork.event_count() >= 1 && fork.event_count() <= events.len());
        assert!(fork.fork_provenance().is_some());
    }
}
