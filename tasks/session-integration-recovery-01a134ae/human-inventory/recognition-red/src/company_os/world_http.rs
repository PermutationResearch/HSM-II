//! Living world: the behaviour a company adds to Company OS by prompting.
//!
//! A model (or a person) proposes a definition; the kernel
//! (`company-os-world`) checks it against the company's accepted definitions;
//! an owner or admin accepts or rejects it; accepted definitions are called by
//! agents and people with no model in the loop. Calls read and write a small
//! per-company key/value state. Everything lands in the append-only
//! `company_world_events` ledger and a governed receipt.
//!
//! The kernel is not `Send` (it shares parsed forms with `Rc`), so every kernel
//! operation happens inside a synchronous helper that takes the loaded rows
//! and returns plain data; no kernel value is held across an `.await`.

mod approvals;
mod grants;
#[path = "world_repairs/mod.rs"]
mod repairs;

use std::collections::BTreeMap;

use axum::{
    extract::{DefaultBodyLimit, Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use company_os_world::{
    builtins::BUILTINS, CallOptions, CallOutcome, CheckReport, Effect, Example, World,
    LANGUAGE_GUIDE,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use super::http_api::{
    lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
    HUMAN_APPROVAL_SCOPE,
};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);

/// Proposals and calls ride the delegated tools scope every `company_*` tool uses.
const SCOPE: &str = super::work_package_governance::SCOPE_TOOLS;
/// Serialises version numbering, head moves and state-writing calls per company.
const WORLD_LOCK_SALT: i64 = 6_120_917_331;
/// Most active definitions a company world holds.
const MAX_ACTIVE_DEFINITIONS: usize = 500;
/// Largest total world state, as stored JSON text.
const MAX_STATE_BYTES: i64 = 8 * 1024 * 1024;
/// Largest examples array or call arguments, as JSON.
const MAX_PAYLOAD_BYTES: usize = 256 * 1024;
/// Arguments kept on a failed call so that a repair can reproduce it.
const MAX_FAILED_ARGS_BYTES: usize = 16 * 1024;
const MAX_TEXT_FIELD: usize = 4000;

pub(super) fn router() -> Router<ConsoleState> {
    let base = "/api/company/companies/:company_id/world";
    Router::new()
        .route(base, get(get_world))
        .route(&format!("{base}/guide"), get(get_guide))
        .route(
            &format!("{base}/definitions"),
            get(list_definitions).post(propose_definition),
        )
        .route(
            &format!("{base}/definitions/:version_id"),
            get(get_definition),
        )
        .route(
            &format!("{base}/definitions/:version_id/decision"),
            post(decide_definition),
        )
        .route(&format!("{base}/heads/:name/rollback"), post(rollback_head))
        .route(&format!("{base}/heads/:name/retire"), post(retire_head))
        .route(&format!("{base}/calls"), post(call_world))
        .route(&format!("{base}/approvals"), get(approvals::list))
        .route(
            &format!("{base}/grants"),
            get(grants::list_grants).post(grants::issue_grant),
        )
        .route(
            &format!("{base}/grants/:grant_id/revoke"),
            post(grants::revoke_grant),
        )
        .route(
            &format!("{base}/calls/:event_id/undo"),
            post(grants::undo_call),
        )
        .route(&format!("{base}/requests"), post(request_capability))
        .route(&format!("{base}/state"), get(list_state))
        .route(&format!("{base}/events"), get(list_events))
        .merge(repairs::router())
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

// ---------------------------------------------------------------------------
// Errors and small helpers
// ---------------------------------------------------------------------------

fn db(error: impl std::fmt::Display) -> ApiError {
    super::db_err("living world", error)
}

fn refuse(status: StatusCode, code: &str, error: impl Into<String>) -> ApiError {
    (status, Json(json!({"error": error.into(), "code": code})))
}

fn pool(state: &ConsoleState) -> Result<&PgPool, ApiError> {
    state.company_db.as_ref().ok_or_else(super::no_db)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn json_len(value: &Value) -> usize {
    serde_json::to_vec(value)
        .map(|v| v.len())
        .unwrap_or(usize::MAX)
}

fn bounded_text(field: &str, value: Option<String>) -> Result<String, ApiError> {
    let value = value.unwrap_or_default().trim().to_string();
    if value.chars().count() > MAX_TEXT_FIELD {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "field_too_long",
            format!("{field} is limited to {MAX_TEXT_FIELD} characters"),
        ));
    }
    Ok(value)
}

async fn world_lock_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), ApiError> {
    projection_lock_tx(tx, company_id).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, $2))")
        .bind(company_id.to_string())
        .bind(WORLD_LOCK_SALT)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Principals
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrincipalKind {
    Agent,
    Human,
}

impl PrincipalKind {
    fn as_str(self) -> &'static str {
        match self {
            PrincipalKind::Agent => "agent",
            PrincipalKind::Human => "human",
        }
    }
}

struct WorldPrincipal {
    token_id: Uuid,
    actor: String,
    kind: PrincipalKind,
    principal_id: Option<Uuid>,
}

/// Authenticates the `x-hsm-principal-token` and classifies it. Company agents
/// and device-authorized human memberships may use the world; nothing else.
async fn principal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<WorldPrincipal, ApiError> {
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            refuse(
                StatusCode::UNAUTHORIZED,
                "principal_required",
                "an authenticated principal token is required for the living world",
            )
        })?;
    let Some((token_id, actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(tx, company_id, token)
            .await
            .map_err(db)?
    else {
        return Err(refuse(
            StatusCode::UNAUTHORIZED,
            "principal_invalid",
            "invalid, expired, revoked, or inactive principal token",
        ));
    };
    let row = sqlx::query(
        "SELECT principal_kind, principal_id FROM company_principal_tokens
          WHERE company_id=$1 AND id=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?
    .ok_or_else(|| {
        refuse(
            StatusCode::UNAUTHORIZED,
            "principal_invalid",
            "principal token is not active",
        )
    })?;
    let kind = match row.get::<Option<String>, _>("principal_kind").as_deref() {
        Some("company_agent") => PrincipalKind::Agent,
        Some("human_membership") => PrincipalKind::Human,
        other => {
            return Err(refuse(
                StatusCode::FORBIDDEN,
                "principal_kind_refused",
                format!(
                    "a {} principal cannot use the living world",
                    other.unwrap_or("legacy unclassified")
                ),
            ))
        }
    };
    Ok(WorldPrincipal {
        token_id,
        actor,
        kind,
        principal_id: row
            .try_get::<Option<Uuid>, _>("principal_id")
            .ok()
            .flatten(),
    })
}

async fn read_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Transaction<'a, Postgres>, ApiError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db)?;
    principal_tx(&mut tx, company_id, headers).await?;
    Ok(tx)
}

/// Opens the tenant transaction for a delegated (tools-scope) mutation and
/// returns the authenticated principal and the governance context.
async fn tools_mutation_tx<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
) -> Result<(Transaction<'a, Postgres>, WorldPrincipal, Value), ApiError> {
    tools_mutation_tx_for_task(state, company_id, headers, admission, None).await
}

async fn tools_mutation_tx_for_task<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    task_id: Option<Uuid>,
) -> Result<(Transaction<'a, Postgres>, WorldPrincipal, Value), ApiError> {
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool(state)?, company_id)
        .await
        .map_err(db)?;
    if let Some(task) = task_id {
        if !super::task_admission::lock_task_admission_scope_tx(&mut tx, company_id, task)
            .await
            .map_err(db)?
        {
            return Err(refuse(
                StatusCode::NOT_FOUND,
                "repair_task_missing",
                "task admission scope absent",
            ));
        }
    }
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE).await?;
    let principal = principal_tx(&mut tx, company_id, headers).await?;
    if principal.actor != actor {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "principal_mismatch",
            "the principal token does not match the admitted actor",
        ));
    }
    Ok((tx, principal, governance))
}

/// An owner or admin human, admitted through the human-approval lane.
struct HumanDecider {
    actor: String,
    governance: Value,
    membership_id: Uuid,
}

async fn human_decision_tx<'a>(
    state: &ConsoleState,
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    subject: (&str, String),
) -> Result<(Transaction<'a, Postgres>, HumanDecider), ApiError> {
    human_decision_tx_for_task(state, pool, company_id, headers, admission, subject, None).await
}

async fn human_decision_tx_for_task<'a>(
    state: &ConsoleState,
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    subject: (&str, String),
    task_id: Option<Uuid>,
) -> Result<(Transaction<'a, Postgres>, HumanDecider), ApiError> {
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db)?;
    if let Some(task) = task_id {
        if !super::task_admission::lock_task_admission_scope_tx(&mut tx, company_id, task)
            .await
            .map_err(db)?
        {
            return Err(refuse(
                StatusCode::NOT_FOUND,
                "repair_task_missing",
                "task admission scope absent",
            ));
        }
    }
    lock_mutation_authority_tx(&mut tx, company_id, HUMAN_APPROVAL_SCOPE).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, headers, admission, HUMAN_APPROVAL_SCOPE).await?;
    let authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db)?;
    let refusal = match &authority {
        None => Some(super::tool_call_approvals::human_membership_required()),
        Some(authority) if !super::agent_oversight::role_is_owner_or_admin(&authority.role) => {
            Some(refuse(
                StatusCode::FORBIDDEN,
                "approval_owner_or_admin_required",
                "an owner or admin human membership decides the living world",
            ))
        }
        Some(_) => None,
    };
    if let Some(refusal) = refusal {
        drop(tx);
        super::http_worker::record_governance_refusal(
            state,
            company_id,
            &actor,
            "world_decision_refused",
            subject.0,
            subject.1,
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let membership_id = authority.expect("refused above when absent").membership_id;
    Ok((
        tx,
        HumanDecider {
            actor,
            governance,
            membership_id,
        },
    ))
}

// ---------------------------------------------------------------------------
// Loading the world
// ---------------------------------------------------------------------------

struct HeadRow {
    name: String,
    version_id: Uuid,
    version: i32,
    source: String,
    examples: Vec<Example>,
}

async fn load_heads_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<Vec<HeadRow>, ApiError> {
    let rows = sqlx::query(
        r#"SELECT h.name, v.id, v.version, v.source, v.examples
             FROM company_world_heads h
             JOIN company_world_versions v ON v.company_id=h.company_id AND v.id=h.version_id
            WHERE h.company_id=$1 AND h.status='active'
            ORDER BY h.name"#,
    )
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    rows.into_iter()
        .map(|row| {
            let examples: Value = row.get("examples");
            Ok(HeadRow {
                name: row.get("name"),
                version_id: row.get("id"),
                version: row.get("version"),
                source: row.get("source"),
                examples: serde_json::from_value(examples)
                    .map_err(|e| db(format!("stored examples: {e}")))?,
            })
        })
        .collect()
}

async fn load_state_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<BTreeMap<String, Value>, ApiError> {
    let rows = sqlx::query("SELECT key, value FROM company_world_state WHERE company_id=$1")
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await
        .map_err(db)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get::<String, _>("key"), row.get::<Value, _>("value")))
        .collect())
}

fn build_world(heads: &[HeadRow], without: Option<&str>) -> Result<World, ApiError> {
    World::load(
        heads
            .iter()
            .filter(|h| Some(h.name.as_str()) != without)
            .map(|h| (h.source.clone(), h.examples.clone()))
            .collect(),
    )
    .map_err(|error| db(format!("an accepted definition no longer loads: {error}")))
}

fn check_against(
    heads: &[HeadRow],
    source: &str,
    examples: &[Example],
) -> Result<CheckReport, ApiError> {
    Ok(build_world(heads, None)?.check(source, examples))
}

fn effect_of(heads: &[HeadRow], name: &str) -> Result<Effect, ApiError> {
    Ok(build_world(heads, None)?.effect_of(name))
}

fn dependents_of(heads: &[HeadRow], name: &str) -> Result<Vec<String>, ApiError> {
    Ok(build_world(heads, None)?
        .dependents(name)
        .into_iter()
        .collect())
}

fn inspect(heads: &[HeadRow]) -> Result<Vec<Value>, ApiError> {
    let world = build_world(heads, None)?;
    Ok(world
        .inspect()
        .into_iter()
        .map(|summary| {
            let head = heads.iter().find(|h| h.name == summary.name);
            let mut value = serde_json::to_value(&summary).unwrap_or(Value::Null);
            if let (Some(head), Some(object)) = (head, value.as_object_mut()) {
                object.insert("version_id".into(), json!(head.version_id));
                object.insert("version".into(), json!(head.version));
                object.insert("source".into(), json!(head.source));
                object.insert("examples".into(), json!(head.examples));
            }
            value
        })
        .collect())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------
// Ledger
// ---------------------------------------------------------------------------

async fn insert_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    kind: &str,
    name: &str,
    version_id: Option<Uuid>,
    actor: (&str, PrincipalKind),
    payload: Value,
) -> Result<Uuid, ApiError> {
    sqlx::query_scalar(
        r#"INSERT INTO company_world_events (company_id, kind, name, version_id, actor, actor_kind, payload)
           VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING id"#,
    )
    .bind(company_id)
    .bind(kind)
    .bind(name)
    .bind(version_id)
    .bind(actor.0)
    .bind(actor.1.as_str())
    .bind(payload)
    .fetch_one(&mut **tx)
    .await
    .map_err(db)
}

const VERSION_COLUMNS: &str = r#"id, name, version, source, source_sha256, examples, doc, params, effect,
    check_report, checks_passed, status, intent, repairs_version_id, repair_of_error, proposed_by,
    proposed_by_kind, proposed_by_principal_id, proposed_at, decided_by, decided_at, decision_note"#;

fn version_json(row: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": row.get::<Uuid, _>("id"),
        "name": row.get::<String, _>("name"),
        "version": row.get::<i32, _>("version"),
        "source": row.get::<String, _>("source"),
        "source_sha256": row.get::<String, _>("source_sha256"),
        "examples": row.get::<Value, _>("examples"),
        "doc": row.get::<String, _>("doc"),
        "params": row.get::<Value, _>("params"),
        "effect": row.get::<String, _>("effect"),
        "check_report": row.get::<Value, _>("check_report"),
        "checks_passed": row.get::<bool, _>("checks_passed"),
        "status": row.get::<String, _>("status"),
        "intent": row.get::<String, _>("intent"),
        "repairs_version_id": row.get::<Option<Uuid>, _>("repairs_version_id"),
        "repair_of_error": row.get::<Option<Value>, _>("repair_of_error"),
        "proposed_by": row.get::<String, _>("proposed_by"),
        "proposed_by_kind": row.get::<String, _>("proposed_by_kind"),
        "proposed_at": row.get::<chrono::DateTime<chrono::Utc>, _>("proposed_at"),
        "decided_by": row.get::<Option<String>, _>("decided_by"),
        "decided_at": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("decided_at"),
        "decision_note": row.get::<Option<String>, _>("decision_note"),
    })
}

async fn fetch_version_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    version_id: Uuid,
    for_update: bool,
) -> Result<sqlx::postgres::PgRow, ApiError> {
    let sql = format!(
        "SELECT {VERSION_COLUMNS} FROM company_world_versions WHERE company_id=$1 AND id=$2{}",
        if for_update { " FOR UPDATE" } else { "" }
    );
    sqlx::query(&sql)
        .bind(company_id)
        .bind(version_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| {
            refuse(
                StatusCode::NOT_FOUND,
                "not_found",
                "world definition version not found",
            )
        })
}

fn stored_examples(row: &sqlx::postgres::PgRow) -> Result<Vec<Example>, ApiError> {
    serde_json::from_value(row.get::<Value, _>("examples"))
        .map_err(|e| db(format!("stored examples: {e}")))
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

async fn get_world(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let counts = sqlx::query(
        r#"SELECT
             (SELECT count(*) FROM company_world_versions WHERE company_id=$1 AND status='pending_review') AS pending,
             (SELECT count(*) FROM company_world_heads WHERE company_id=$1 AND status='retired') AS retired,
             (SELECT count(*) FROM company_world_state WHERE company_id=$1) AS state_keys,
             (SELECT COALESCE(sum(octet_length(value::text)),0) FROM company_world_state WHERE company_id=$1) AS state_bytes"#,
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let definitions = inspect(&heads)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({
        "company_id": company_id,
        "definitions": definitions,
        "snapshot": grants::snapshot(&heads),
        "repair_capabilities": {
            "beads_publication": cfg!(feature = "beads-bridge"),
            "canonical_verification": cfg!(feature = "execution-lanes"),
            "enrollment_required": true,
        },
        "pending_review": counts.get::<i64, _>("pending"),
        "retired": counts.get::<i64, _>("retired"),
        "state": {
            "keys": counts.get::<i64, _>("state_keys"),
            "bytes": counts.get::<i64, _>("state_bytes"),
            "max_bytes": MAX_STATE_BYTES,
        },
        "limits": {
            "max_active_definitions": MAX_ACTIVE_DEFINITIONS,
            "call_fuel": CallOptions::default().fuel,
        },
    })))
}

async fn get_guide(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let tx = read_tx(pool(&state)?, company_id, &headers).await?;
    tx.commit().await.map_err(db)?;
    let builtins: Vec<Value> = BUILTINS
        .iter()
        .map(|(name, effect)| json!({"name": name, "effect": Effect::from(*effect).as_str()}))
        .collect();
    Ok(Json(json!({"guide": LANGUAGE_GUIDE, "builtins": builtins})))
}

#[derive(Deserialize)]
struct ListDefinitionsQuery {
    status: Option<String>,
    name: Option<String>,
    limit: Option<i64>,
}

async fn list_definitions(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListDefinitionsQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let sql = format!(
        "SELECT {VERSION_COLUMNS} FROM company_world_versions
          WHERE company_id=$1 AND ($2::text IS NULL OR status=$2) AND ($3::text IS NULL OR name=$3)
          ORDER BY proposed_at DESC LIMIT $4"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(query.status.filter(|s| !s.is_empty()))
        .bind(query.name.filter(|s| !s.is_empty()))
        .bind(query.limit.unwrap_or(100).clamp(1, 500))
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"versions": rows.iter().map(version_json).collect::<Vec<_>>()}),
    ))
}

async fn get_definition(
    State(state): State<ConsoleState>,
    Path((company_id, version_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let row = fetch_version_tx(&mut tx, company_id, version_id, false).await?;
    let name: String = row.get("name");
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let head = heads.iter().find(|h| h.name == name).map(|h| h.version_id);
    let dependents = dependents_of(&heads, &name)?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({
        "version": version_json(&row),
        "head_version_id": head,
        "is_head": head == Some(version_id),
        "dependents": dependents,
    })))
}

#[derive(Deserialize)]
struct ListStateQuery {
    prefix: Option<String>,
    limit: Option<i64>,
}

async fn list_state(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListStateQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let prefix = query.prefix.unwrap_or_default();
    let rows = sqlx::query(
        r#"SELECT key, value, revision, updated_by, updated_at FROM company_world_state
            WHERE company_id=$1 AND starts_with(key, $2) ORDER BY key LIMIT $3"#,
    )
    .bind(company_id)
    .bind(&prefix)
    .bind(query.limit.unwrap_or(200).clamp(1, 1000))
    .fetch_all(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    let entries: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "key": row.get::<String, _>("key"),
                "value": row.get::<Value, _>("value"),
                "revision": row.get::<i64, _>("revision"),
                "updated_by": row.get::<String, _>("updated_by"),
                "updated_at": row.get::<chrono::DateTime<chrono::Utc>, _>("updated_at"),
            })
        })
        .collect();
    Ok(Json(json!({"prefix": prefix, "entries": entries})))
}

#[derive(Deserialize)]
struct ListEventsQuery {
    name: Option<String>,
    limit: Option<i64>,
}

/// Prior values are retained for server-side undo, not copied into agent memory.
fn public_event_payload(mut payload: Value) -> Value {
    if let Some(object) = payload.as_object_mut() {
        object.remove("write_history");
    }
    payload
}

async fn list_events(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListEventsQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_tx(pool(&state)?, company_id, &headers).await?;
    let rows = sqlx::query(
        r#"SELECT id, kind, name, version_id, actor, actor_kind, payload, created_at
             FROM company_world_events
            WHERE company_id=$1 AND ($2::text IS NULL OR name=$2)
            ORDER BY created_at DESC, id DESC LIMIT $3"#,
    )
    .bind(company_id)
    .bind(query.name.filter(|s| !s.is_empty()))
    .bind(query.limit.unwrap_or(50).clamp(1, 500))
    .fetch_all(&mut *tx)
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    let events: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "kind": row.get::<String, _>("kind"),
                "name": row.get::<String, _>("name"),
                "version_id": row.get::<Option<Uuid>, _>("version_id"),
                "actor": row.get::<String, _>("actor"),
                "actor_kind": row.get::<String, _>("actor_kind"),
                "payload": public_event_payload(row.get::<Value, _>("payload")),
                "created_at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            })
        })
        .collect();
    Ok(Json(json!({"events": events})))
}

// ---------------------------------------------------------------------------
// Propose
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeBody {
    source: String,
    #[serde(default)]
    examples: Vec<Value>,
    #[serde(default)]
    intent: Option<String>,
    #[serde(default)]
    repairs_version_id: Option<Uuid>,
    #[serde(default)]
    repair_of_error: Option<Value>,
}

fn parse_examples(raw: &[Value]) -> Result<Vec<Example>, ApiError> {
    if json_len(&Value::Array(raw.to_vec())) > MAX_PAYLOAD_BYTES {
        return Err(refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "examples_too_large",
            format!("examples are limited to {MAX_PAYLOAD_BYTES} bytes"),
        ));
    }
    raw.iter()
        .enumerate()
        .map(|(index, example)| {
            serde_json::from_value(example.clone()).map_err(|error| {
                refuse(
                    StatusCode::BAD_REQUEST,
                    "invalid_example",
                    format!("example {index}: {error}"),
                )
            })
        })
        .collect()
}

async fn propose_definition(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    bound: Option<Extension<super::run_capability_actions::VerifiedBoundMcpContext>>,
    Json(body): Json<ProposeBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let examples = parse_examples(&body.examples)?;
    let intent = bounded_text("intent", body.intent.clone())?;
    let repair_task =
        resolve_repair_builder_task(&state, company_id, &headers, bound.as_ref().map(|b| &b.0))
            .await?;
    let (mut tx, principal, governance) =
        tools_mutation_tx_for_task(&state, company_id, &headers, &admission, repair_task).await?;
    world_lock_tx(&mut tx, company_id).await?;
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let report = check_against(&heads, &body.source, &examples)?;
    let Some(name) = report.name.clone() else {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "error": "the source is not a readable definition",
                "code": "definition_unreadable",
                "check_report": report,
            })),
        ));
    };
    if let Some(repairs) = body.repairs_version_id {
        fetch_version_tx(&mut tx, company_id, repairs, false).await?;
    }
    let examples_json = serde_json::to_value(&examples).map_err(db)?;
    let duplicate: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_world_versions
            WHERE company_id=$1 AND name=$2 AND source_sha256=$3 AND examples=$4
              AND status IN ('pending_review','failed_checks')
            ORDER BY version DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&name)
    .bind(&report.source_sha256)
    .bind(&examples_json)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    if let Some(existing) = duplicate {
        let row = fetch_version_tx(&mut tx, company_id, existing, false).await?;
        if report.ok {
            repairs::verification::bind_proposal_tx(
                &mut tx,
                company_id,
                existing,
                &principal,
                bound.as_ref().map(|b| &b.0),
            )
            .await?;
        }
        tx.commit().await.map_err(db)?;
        return Ok((
            StatusCode::OK,
            Json(json!({"duplicate": true, "version": version_json(&row), "check_report": report})),
        ));
    }
    let next_version: i32 = sqlx::query_scalar(
        "SELECT COALESCE(max(version),0)+1 FROM company_world_versions WHERE company_id=$1 AND name=$2",
    )
    .bind(company_id)
    .bind(&name)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let status = if report.ok {
        "pending_review"
    } else {
        "failed_checks"
    };
    let sql = format!(
        r#"INSERT INTO company_world_versions
             (company_id, name, version, source, source_sha256, examples, doc, params, effect,
              check_report, checks_passed, status, intent, repairs_version_id, repair_of_error,
              proposed_by, proposed_by_kind, proposed_by_principal_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)
           RETURNING {VERSION_COLUMNS}"#
    );
    let row = sqlx::query(&sql)
        .bind(company_id)
        .bind(&name)
        .bind(next_version)
        .bind(&body.source)
        .bind(&report.source_sha256)
        .bind(&examples_json)
        .bind(&report.doc)
        .bind(json!(report.params))
        .bind(report.effect.as_str())
        .bind(serde_json::to_value(&report).map_err(db)?)
        .bind(report.ok)
        .bind(status)
        .bind(&intent)
        .bind(body.repairs_version_id)
        .bind(&body.repair_of_error)
        .bind(&principal.actor)
        .bind(principal.kind.as_str())
        .bind(principal.principal_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    let version_id: Uuid = row.get("id");
    if report.ok {
        repairs::verification::bind_proposal_tx(
            &mut tx,
            company_id,
            version_id,
            &principal,
            bound.as_ref().map(|b| &b.0),
        )
        .await?;
    }
    let payload = json!({
        "version": next_version,
        "checks_passed": report.ok,
        "effect": report.effect.as_str(),
        "issues": report.issues.len(),
        "source_sha256": report.source_sha256,
        "repairs_version_id": body.repairs_version_id,
    });
    insert_event_tx(
        &mut tx,
        company_id,
        "proposed",
        &name,
        Some(version_id),
        (&principal.actor, principal.kind),
        payload.clone(),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &principal.actor,
        "world_definition_proposed",
        "world_definition",
        &version_id.to_string(),
        payload,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "duplicate": false,
            "version": version_json(&row),
            "check_report": report,
            "next": if report.ok {
                "An owner or admin accepts or rejects it on the World page (/workspace/world)."
            } else {
                "Fix the reported issues and propose again."
            },
        })),
    ))
}

// ---------------------------------------------------------------------------
// Decide, roll back, retire
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionBody {
    decision: String,
    #[serde(default)]
    note: Option<String>,
}

async fn decide_definition(
    State(state): State<ConsoleState>,
    Path((company_id, version_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, ApiError> {
    let accept = match body.decision.as_str() {
        "accept" => true,
        "reject" => false,
        _ => {
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                "invalid_decision",
                "decision must be \"accept\" or \"reject\"",
            ))
        }
    };
    let note = bounded_text("note", body.note)?;
    let pool = pool(&state)?;
    let (mut tx, decider) = human_decision_tx(
        &state,
        pool,
        company_id,
        &headers,
        &admission,
        ("world_definition", version_id.to_string()),
    )
    .await?;
    world_lock_tx(&mut tx, company_id).await?;
    let row = fetch_version_tx(&mut tx, company_id, version_id, true).await?;
    let status: String = row.get("status");
    if status != "pending_review" {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error": "only a version awaiting review can be decided", "code": "not_pending", "status": status}),
            ),
        ));
    }
    if accept {
        accept_version(&state, tx, company_id, &decider, &row, &note).await
    } else {
        reject_version(tx, company_id, &decider, &row, &note).await
    }
}

async fn reject_version(
    mut tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    decider: &HumanDecider,
    row: &sqlx::postgres::PgRow,
    note: &str,
) -> Result<Json<Value>, ApiError> {
    let version_id: Uuid = row.get("id");
    let name: String = row.get("name");
    let sql = format!(
        "UPDATE company_world_versions SET status='rejected', decided_by=$3, decided_at=now(), decision_note=$4
          WHERE company_id=$1 AND id=$2 AND status='pending_review' RETURNING {VERSION_COLUMNS}"
    );
    let updated = sqlx::query(&sql)
        .bind(company_id)
        .bind(version_id)
        .bind(&decider.actor)
        .bind(note)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    let payload = json!({"note": note});
    insert_event_tx(
        &mut tx,
        company_id,
        "rejected",
        &name,
        Some(version_id),
        (&decider.actor, PrincipalKind::Human),
        payload.clone(),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &decider.actor,
        "world_definition_rejected",
        "world_definition",
        &version_id.to_string(),
        payload,
        &decider.governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({"version": version_json(&updated)})))
}

/// A person may accept their own pure or state-reading proposal; a proposal
/// that writes state needs a second person.
fn require_separate_acceptor(
    decider: &HumanDecider,
    row: &sqlx::postgres::PgRow,
    effect: Effect,
) -> Result<(), ApiError> {
    let proposed_by_kind: String = row.get("proposed_by_kind");
    if proposed_by_kind != "human" || effect != Effect::WritesState {
        return Ok(());
    }
    let proposed_by: String = row.get("proposed_by");
    let proposer_principal: Option<Uuid> = row.get("proposed_by_principal_id");
    super::separate_verifier::require_distinct_verifier(
        &decider.actor,
        &proposed_by,
        "accepting a state-writing world definition",
    )?;
    if proposer_principal == Some(decider.membership_id) {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "separate_verifier_required",
            "a state-writing definition is accepted by someone other than its proposer",
        ));
    }
    Ok(())
}

async fn accept_version(
    state: &ConsoleState,
    mut tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    decider: &HumanDecider,
    row: &sqlx::postgres::PgRow,
    note: &str,
) -> Result<Json<Value>, ApiError> {
    let version_id: Uuid = row.get("id");
    let name: String = row.get("name");
    if !row.get::<bool, _>("checks_passed") {
        return Err(refuse(
            StatusCode::CONFLICT,
            "checks_failed",
            "a version that failed its checks cannot be accepted",
        ));
    }
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let source: String = row.get("source");
    let examples = stored_examples(row)?;
    // The world may have changed since the proposal: check again against it.
    let report = check_against(&heads, &source, &examples)?;
    if !report.ok {
        sqlx::query(
            "UPDATE company_world_versions SET check_report=$3, checks_passed=false, status='failed_checks', effect=$4
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(version_id)
        .bind(serde_json::to_value(&report).map_err(db)?)
        .bind(report.effect.as_str())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "the world changed since this proposal and it no longer passes its checks",
                "code": "checks_failed_on_accept",
                "check_report": report,
            })),
        ));
    }
    if let Err(refusal) = require_separate_acceptor(decider, row, report.effect) {
        drop(tx);
        super::http_worker::record_governance_refusal(
            state,
            company_id,
            &decider.actor,
            "world_definition_acceptance_refused",
            "world_definition",
            version_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let previous = heads.iter().find(|h| h.name == name).map(|h| h.version_id);
    if previous.is_none() && heads.len() >= MAX_ACTIVE_DEFINITIONS {
        return Err(refuse(
            StatusCode::CONFLICT,
            "world_full",
            format!("a company world holds at most {MAX_ACTIVE_DEFINITIONS} active definitions"),
        ));
    }
    let sql = format!(
        "UPDATE company_world_versions
            SET status='accepted', decided_by=$3, decided_at=now(), decision_note=$4,
                check_report=$5, effect=$6
          WHERE company_id=$1 AND id=$2 AND status='pending_review' RETURNING {VERSION_COLUMNS}"
    );
    let updated = sqlx::query(&sql)
        .bind(company_id)
        .bind(version_id)
        .bind(&decider.actor)
        .bind(note)
        .bind(serde_json::to_value(&report).map_err(db)?)
        .bind(report.effect.as_str())
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    move_head_tx(&mut tx, company_id, &name, version_id, &decider.actor).await?;
    // Acceptance is also the repair's human-review handoff. Keep this projection
    // in the same transaction as the accepted head and its decision receipt.
    sqlx::query("UPDATE company_world_repair_episodes SET stage='accepted',last_error=NULL,updated_at=now() WHERE company_id=$1 AND candidate_version_id=$2 AND stage NOT IN ('closed','disposition')")
        .bind(company_id).bind(version_id).execute(&mut *tx).await.map_err(db)?;
    let payload = json!({
        "note": note,
        "effect": report.effect.as_str(),
        "previous_version_id": previous,
    });
    insert_event_tx(
        &mut tx,
        company_id,
        "accepted",
        &name,
        Some(version_id),
        (&decider.actor, PrincipalKind::Human),
        payload.clone(),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &decider.actor,
        "world_definition_accepted",
        "world_definition",
        &version_id.to_string(),
        payload,
        &decider.governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"version": version_json(&updated), "previous_version_id": previous}),
    ))
}

async fn move_head_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    name: &str,
    version_id: Uuid,
    actor: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        r#"INSERT INTO company_world_heads (company_id, name, version_id, status, updated_by, updated_at)
           VALUES ($1,$2,$3,'active',$4,now())
           ON CONFLICT (company_id, name)
           DO UPDATE SET version_id=EXCLUDED.version_id, status='active',
                         updated_by=EXCLUDED.updated_by, updated_at=now()"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(version_id)
    .bind(actor)
    .execute(&mut **tx)
    .await
    .map_err(db)?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RollbackBody {
    version_id: Uuid,
    #[serde(default)]
    note: Option<String>,
}

async fn rollback_head(
    State(state): State<ConsoleState>,
    Path((company_id, name)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<RollbackBody>,
) -> Result<Json<Value>, ApiError> {
    let note = bounded_text("note", body.note)?;
    let pool = pool(&state)?;
    let (mut tx, decider) = human_decision_tx(
        &state,
        pool,
        company_id,
        &headers,
        &admission,
        ("world_head", name.clone()),
    )
    .await?;
    world_lock_tx(&mut tx, company_id).await?;
    let target = fetch_version_tx(&mut tx, company_id, body.version_id, false).await?;
    if target.get::<String, _>("name") != name || target.get::<String, _>("status") != "accepted" {
        return Err(refuse(
            StatusCode::CONFLICT,
            "not_an_accepted_version",
            "roll back only to an earlier accepted version of the same definition",
        ));
    }
    let current: Option<Uuid> = sqlx::query_scalar(
        "SELECT version_id FROM company_world_heads WHERE company_id=$1 AND name=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(&name)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let Some(current) = current else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            "not_found",
            "no definition with that name",
        ));
    };
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let report = check_against(
        &heads,
        &target.get::<String, _>("source"),
        &stored_examples(&target)?,
    )?;
    if !report.ok {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "that version no longer passes its checks against the current world",
                "code": "rollback_checks_failed",
                "check_report": report,
            })),
        ));
    }
    move_head_tx(&mut tx, company_id, &name, body.version_id, &decider.actor).await?;
    let payload =
        json!({"from_version_id": current, "to_version_id": body.version_id, "note": note});
    insert_event_tx(
        &mut tx,
        company_id,
        "rolled_back",
        &name,
        Some(body.version_id),
        (&decider.actor, PrincipalKind::Human),
        payload.clone(),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &decider.actor,
        "world_definition_rolled_back",
        "world_head",
        &name,
        payload,
        &decider.governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"name": name, "version_id": body.version_id, "previous_version_id": current}),
    ))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RetireBody {
    #[serde(default)]
    note: Option<String>,
}

async fn retire_head(
    State(state): State<ConsoleState>,
    Path((company_id, name)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<RetireBody>,
) -> Result<Json<Value>, ApiError> {
    let note = bounded_text("note", body.note)?;
    let pool = pool(&state)?;
    let (mut tx, decider) = human_decision_tx(
        &state,
        pool,
        company_id,
        &headers,
        &admission,
        ("world_head", name.clone()),
    )
    .await?;
    world_lock_tx(&mut tx, company_id).await?;
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let Some(head) = heads.iter().find(|h| h.name == name) else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            "not_found",
            "no active definition with that name",
        ));
    };
    let version_id = head.version_id;
    let dependents = dependents_of(&heads, &name)?;
    if !dependents.is_empty() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "other definitions call this one; retire or change them first",
                "code": "has_dependents",
                "dependents": dependents,
            })),
        ));
    }
    sqlx::query(
        "UPDATE company_world_heads SET status='retired', updated_by=$3, updated_at=now()
          WHERE company_id=$1 AND name=$2",
    )
    .bind(company_id)
    .bind(&name)
    .bind(&decider.actor)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    let payload = json!({"version_id": version_id, "note": note});
    insert_event_tx(
        &mut tx,
        company_id,
        "retired",
        &name,
        Some(version_id),
        (&decider.actor, PrincipalKind::Human),
        payload.clone(),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &decider.actor,
        "world_definition_retired",
        "world_head",
        &name,
        payload,
        &decider.governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(Json(
        json!({"name": name, "retired_version_id": version_id}),
    ))
}

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallBody {
    /// Evaluate the call without committing its writes or consuming authority.
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    args: Vec<Value>,
    /// A read-only expression over the accepted definitions, instead of a name.
    #[serde(default)]
    expression: Option<String>,
}

enum CallTarget {
    Definition(String),
    Expression(String),
}

fn call_target(body: &CallBody) -> Result<CallTarget, ApiError> {
    if json_len(&Value::Array(body.args.clone())) > MAX_PAYLOAD_BYTES {
        return Err(refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "args_too_large",
            format!("call arguments are limited to {MAX_PAYLOAD_BYTES} bytes"),
        ));
    }
    match (&body.name, &body.expression) {
        (Some(name), None) if !name.trim().is_empty() => {
            Ok(CallTarget::Definition(name.trim().to_string()))
        }
        (None, Some(expression)) if !expression.trim().is_empty() => {
            if !body.args.is_empty() {
                return Err(refuse(
                    StatusCode::BAD_REQUEST,
                    "invalid_call",
                    "an expression takes no args",
                ));
            }
            if expression.len() > 16 * 1024 {
                return Err(refuse(
                    StatusCode::BAD_REQUEST,
                    "invalid_call",
                    "expressions are limited to 16 KiB",
                ));
            }
            Ok(CallTarget::Expression(expression.clone()))
        }
        _ => Err(refuse(
            StatusCode::BAD_REQUEST,
            "invalid_call",
            "give either a definition name (with args) or an expression",
        )),
    }
}

#[cfg(test)]
fn run_call(
    heads: &[HeadRow],
    target: &CallTarget,
    args: &[Value],
    state: BTreeMap<String, Value>,
) -> Result<CallOutcome, ApiError> {
    run_call_at(heads, target, args, state, now_ms())
}

fn run_call_at(
    heads: &[HeadRow],
    target: &CallTarget,
    args: &[Value],
    state: BTreeMap<String, Value>,
    call_now_ms: i64,
) -> Result<CallOutcome, ApiError> {
    let world = build_world(heads, None)?;
    let options = CallOptions {
        allow_writes: true,
        now_ms: call_now_ms,
        ..CallOptions::default()
    };
    Ok(match target {
        CallTarget::Definition(name) => world.call(name, args, state, &options),
        CallTarget::Expression(expression) => world.eval_expression(expression, state, &options),
    })
}

async fn apply_writes_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    outcome: &CallOutcome,
    actor: &str,
    event_id: Uuid,
) -> Result<(), ApiError> {
    for write in &outcome.writes {
        match &write.value {
            Some(value) => {
                sqlx::query(
                    r#"INSERT INTO company_world_state (company_id, key, value, updated_by, updated_by_event_id)
                       VALUES ($1,$2,$3,$4,$5)
                       ON CONFLICT (company_id, key) DO UPDATE
                         SET value=EXCLUDED.value, revision=company_world_state.revision+1,
                             updated_by=EXCLUDED.updated_by, updated_by_event_id=EXCLUDED.updated_by_event_id,
                             updated_at=now()"#,
                )
                .bind(company_id)
                .bind(&write.key)
                .bind(value)
                .bind(actor)
                .bind(event_id)
                .execute(&mut **tx)
                .await
                .map_err(db)?;
            }
            None => {
                sqlx::query("DELETE FROM company_world_state WHERE company_id=$1 AND key=$2")
                    .bind(company_id)
                    .bind(&write.key)
                    .execute(&mut **tx)
                    .await
                    .map_err(db)?;
            }
        }
    }
    let total: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(octet_length(value::text)),0) FROM company_world_state WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    if total > MAX_STATE_BYTES {
        return Err(refuse(
            StatusCode::CONFLICT,
            "world_state_full",
            format!("world state would hold {total} bytes; the limit is {MAX_STATE_BYTES}"),
        ));
    }
    Ok(())
}

async fn call_world(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    bound: Option<Extension<super::run_capability_actions::VerifiedBoundMcpContext>>,
    Json(body): Json<CallBody>,
) -> Result<Json<Value>, ApiError> {
    let target = call_target(&body)?;
    let context = bound.map(|Extension(context)| context);
    if context
        .as_ref()
        .is_some_and(|context| context.company_id != company_id)
    {
        return Err(refuse(
            StatusCode::FORBIDDEN,
            "run_capability_http_company",
            "request company differs from verified run",
        ));
    }
    let run_id = context.as_ref().map(|context| context.run_id);
    let task_id = context.as_ref().and_then(|context| context.task_id);
    let (mut tx, principal, governance) =
        tools_mutation_tx(&state, company_id, &headers, &admission).await?;
    // Definitions and state are evaluated under the same lock as authorization.
    // This also prevents a read-only classification racing a new writing head.
    world_lock_tx(&mut tx, company_id).await?;
    let heads = load_heads_tx(&mut tx, company_id).await?;
    let (name, version_id) = match &target {
        CallTarget::Definition(name) => {
            let head = heads.iter().find(|h| &h.name == name).ok_or_else(|| {
                refuse(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    format!("no accepted definition named '{name}'"),
                )
            })?;
            (name.clone(), Some(head.version_id))
        }
        CallTarget::Expression(_) => ("(expression)".to_string(), None),
    };
    let world_state = load_state_tx(&mut tx, company_id).await?;
    let call_now_ms = now_ms();
    let outcome = run_call_at(
        &heads,
        &target,
        &body.args,
        world_state.clone(),
        call_now_ms,
    )?;
    if body.dry_run {
        tx.commit().await.map_err(db)?;
        return Ok(Json(
            json!({"name":name,"version_id":version_id,"dry_run":true,"outcome":outcome}),
        ));
    }
    let history = grants::write_history(&outcome, &world_state);
    let mut authorization = json!({"tier":"automatic_read_only"});
    if outcome.ok && !outcome.writes.is_empty() {
        if let Some(grant_id) =
            grants::consume_grant_tx(&mut tx, company_id, &principal, &name, &heads, &outcome)
                .await?
        {
            authorization = json!({"tier":"standing_grant","grant_id":grant_id});
        } else {
            let approval_key = grants::exact_approval_key(
                company_id,
                &principal,
                &name,
                body.expression.as_deref(),
                &heads,
                &body.args,
                &history,
                context.as_ref(),
            );
            let summary = format!("World call '{}' writes {} keys; no matching scoped standing grant. Accepted version: {:?}.",name,outcome.writes.len(),version_id);
            let approval = super::tool_call_approvals::admit_approval_tx(
                &mut tx,
                company_id,
                &principal.actor,
                run_id,
                task_id,
                &approval_key,
                "company_world_call",
                "internal_mutation",
                &summary,
            )
            .await
            .map_err(db)?;
            match approval {
                super::tool_call_approvals::ToolCallApproval::Allowed {
                    approval_request_id,
                    ..
                } => {
                    authorization = json!({"tier":"single_call_approval","approval_request_id":approval_request_id});
                }
                other => {
                    let (approval_request_id, code, message) = match other {
                        super::tool_call_approvals::ToolCallApproval::Pending {
                            approval_request_id,
                        } => (
                            approval_request_id,
                            "world_call_approval_required",
                            "a human must approve this exact state-writing call",
                        ),
                        super::tool_call_approvals::ToolCallApproval::Rejected {
                            approval_request_id,
                            ..
                        } => (
                            approval_request_id,
                            "world_call_approval_rejected",
                            "a human rejected this exact state-writing call",
                        ),
                        _ => unreachable!(),
                    };
                    sqlx::query("UPDATE company_approval_requests SET request_payload=request_payload || $3 WHERE company_id=$1 AND id=$2 AND status='pending'")
                        .bind(company_id).bind(approval_request_id)
                        .bind(json!({"world_call":{"name":name,"version_id":version_id,"expression":body.expression,"args":body.args,"write_history":history}}))
                        .execute(&mut *tx).await.map_err(db)?;
                    // Commit the inbox request but never the unapproved world writes.
                    tx.commit().await.map_err(db)?;
                    let refusal = (
                        StatusCode::FORBIDDEN,
                        Json(
                            json!({"error":message,"code":code,"approval_request_id":approval_request_id,"name":name,"version_id":version_id}),
                        ),
                    );
                    super::http_worker::record_governance_refusal(
                        &state,
                        company_id,
                        &principal.actor,
                        "world_call_refused",
                        "world_definition",
                        name,
                        refusal.0,
                        &refusal.1 .0,
                    )
                    .await;
                    return Err(refusal);
                }
            }
        }
    }
    let args_text = serde_json::to_string(&body.args).unwrap_or_default();
    let mut payload = json!({
        "ok": outcome.ok,
        "authorization": authorization,
        "run_id": run_id,
        "task_id": task_id,
        "write_history": history,
        "effect": outcome.effect.as_str(),
        "fuel_used": outcome.fuel_used,
        "args_sha256": sha256_hex(args_text.as_bytes()),
        "writes": outcome.writes.iter().map(|w| json!({"key": w.key, "deleted": w.value.is_none()})).collect::<Vec<_>>(),
    });
    if let CallTarget::Expression(expression) = &target {
        payload["expression"] = json!(expression);
    }
    if let Some(error) = &outcome.error {
        payload["error"] = serde_json::to_value(error).unwrap_or(Value::Null);
        if args_text.len() <= MAX_FAILED_ARGS_BYTES {
            payload["args"] = json!(body.args);
        }
    }
    let kind = if outcome.ok { "called" } else { "call_failed" };
    let event_id = insert_event_tx(
        &mut tx,
        company_id,
        kind,
        &name,
        version_id,
        (&principal.actor, principal.kind),
        payload.clone(),
    )
    .await?;
    if !outcome.ok {
        repairs::retain_failure_tx(
            &mut tx,
            company_id,
            event_id,
            &heads,
            &body.args,
            &world_state,
            call_now_ms,
            &outcome,
        )
        .await?;
    }
    if outcome.ok && !outcome.writes.is_empty() {
        apply_writes_tx(&mut tx, company_id, &outcome, &principal.actor, event_id).await?;
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &principal.actor,
            "world_state_written",
            "world_definition",
            &name,
            public_event_payload(payload),
            &governance,
        )
        .await?;
    }
    tx.commit().await.map_err(db)?;
    Ok(Json(json!({
        "name": name,
        "version_id": version_id,
        "event_id": event_id,
        "outcome": outcome,
    })))
}

// ---------------------------------------------------------------------------
// Requests: a person asks for a capability; an agent builds it
// ---------------------------------------------------------------------------

/// The tools a world-building task's run may use, and nothing more than the
/// deployment baseline besides. Proposals still go to a person for a decision.
pub(crate) const WORLD_BUILDER_TOOLS: &[&str] = &[
    "company_world_inspect",
    "company_world_history",
    "company_world_propose",
    "company_world_repair",
    "company_world_call",
];

/// The task-layer guardrail document that admits exactly the world tools.
pub(crate) fn world_builder_step_policy() -> Value {
    let tool_policy: serde_json::Map<String, Value> = WORLD_BUILDER_TOOLS
        .iter()
        .map(|tool| ((*tool).to_string(), json!("allow")))
        .collect();
    json!({"guardrails": {"tool_policy": tool_policy}})
}

fn world_request_specification(intent: &str) -> String {
    format!(
        "A person asked for this capability in the company's living world:\n\n> {}\n\n\
         Build it as world definitions:\n\
         1. Call company_world_inspect with include_guide=true to read the language and what already exists.\n\
         2. Propose small definitions with company_world_propose, helpers first, each with worked examples \
            (its tests). Reuse accepted definitions instead of duplicating them. Pass the request above as `intent`.\n\
         3. If a proposal fails its checks, fix the reported issues and propose again.\n\
         4. Finish by telling the person which definitions await their decision on the World page \
            (/workspace/world) and how to call them once accepted. You cannot accept them yourself.\n\
         If the request needs something the world cannot do (I/O, email, payments, other systems), say so \
         plainly instead of approximating it.",
        intent.replace('\n', "\n> ")
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestBody {
    intent: String,
}

async fn request_capability(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<RequestBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let intent = bounded_text("intent", Some(body.intent))?;
    if intent.is_empty() {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "intent_required",
            "say what the capability should do",
        ));
    }
    let (mut tx, principal, governance) =
        tools_mutation_tx(&state, company_id, &headers, &admission).await?;
    let title_text: String = intent.chars().take(80).collect();
    let task_body = super::http_tasks::CreateTaskBody {
        title: format!("World: {title_text}"),
        specification: Some(world_request_specification(&intent)),
        capability_refs: Some(
            WORLD_BUILDER_TOOLS
                .iter()
                .map(|tool| json!({"kind": "tool", "ref": tool, "role": "optional"}))
                .collect(),
        ),
        source: Some("living_world".into()),
        intent: Some(intent.clone()),
        tags: Some(vec!["living-world".into()]),
        ..Default::default()
    };
    let created = super::http_tasks::create_task_tx(
        &mut tx,
        company_id,
        &principal.actor,
        &governance,
        task_body,
    )
    .await?;
    let task_id = created.task.id;
    sqlx::query("UPDATE tasks SET step_policy = step_policy || $3 WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .bind(world_builder_step_policy())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let payload = json!({"task_id": task_id, "intent": intent, "tools": WORLD_BUILDER_TOOLS});
    insert_event_tx(
        &mut tx,
        company_id,
        "requested",
        "(request)",
        None,
        (&principal.actor, principal.kind),
        payload.clone(),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &principal.actor,
        "world_capability_requested",
        "task",
        &task_id.to_string(),
        payload,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"task": created.task, "tools": WORLD_BUILDER_TOOLS})),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_request_grants_exactly_the_world_tools() {
        let policy = world_builder_step_policy();
        let tools = policy["guardrails"]["tool_policy"]
            .as_object()
            .expect("tool policy");
        assert_eq!(tools.len(), WORLD_BUILDER_TOOLS.len());
        assert!(tools.values().all(|d| d == "allow"));
        assert!(
            serde_json::to_vec(&policy).unwrap().len() < 4096,
            "fits the tasks.step_policy check"
        );
        let layer = company_os_core::guardrail_contract::GuardrailLayer::from_policy_document(
            Default::default(),
            &policy,
        )
        .expect("the task layer compiles");
        assert_eq!(layer.tool_policy.len(), WORLD_BUILDER_TOOLS.len());
        let spec = world_request_specification("track overdue invoices\nper customer");
        assert!(spec.contains("> track overdue invoices\n> per customer"));
        assert!(spec.contains("company_world_propose"));
    }

    fn body(value: Value) -> CallBody {
        serde_json::from_value(value).expect("call body")
    }

    #[test]
    fn a_call_names_a_definition_or_an_expression_but_not_both() {
        assert!(
            matches!(call_target(&body(json!({"name": "f", "args": [1]}))), Ok(CallTarget::Definition(n)) if n == "f")
        );
        assert!(matches!(
            call_target(&body(json!({"expression": "(+ 1 2)"}))),
            Ok(CallTarget::Expression(_))
        ));
        assert!(call_target(&body(json!({"name": "f", "expression": "(f)"}))).is_err());
        assert!(call_target(&body(json!({}))).is_err());
        assert!(call_target(&body(json!({"expression": "(f)", "args": [1]}))).is_err());
    }

    #[test]
    fn examples_are_parsed_with_their_index_in_errors() {
        let ok = parse_examples(&[json!({"args": [1], "expect": 2})]).expect("valid");
        assert_eq!(ok.len(), 1);
        let err = parse_examples(&[json!({"args": "not-a-list"})]).unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1 .0["error"].as_str().unwrap().starts_with("example 0"));
    }

    #[test]
    fn text_fields_are_bounded() {
        assert_eq!(bounded_text("note", Some("  hi ".into())).unwrap(), "hi");
        assert!(bounded_text("note", Some("x".repeat(MAX_TEXT_FIELD + 1))).is_err());
    }

    #[test]
    fn heads_build_a_world_and_report_effects() {
        let heads = vec![
            HeadRow {
                name: "bump!".into(),
                version_id: Uuid::nil(),
                version: 1,
                source: r#"(defn bump! [] (state-update! "n" (fn [n] (inc (or n 0)))))"#.into(),
                examples: Vec::new(),
            },
            HeadRow {
                name: "twice!".into(),
                version_id: Uuid::nil(),
                version: 1,
                source: "(defn twice! [] (bump!) (bump!))".into(),
                examples: Vec::new(),
            },
        ];
        assert_eq!(effect_of(&heads, "twice!").unwrap(), Effect::WritesState);
        assert_eq!(dependents_of(&heads, "bump!").unwrap(), vec!["twice!"]);
        let outcome = run_call(
            &heads,
            &CallTarget::Definition("twice!".into()),
            &[],
            BTreeMap::new(),
        )
        .unwrap();
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.value, Some(json!(2)));
        assert_eq!(outcome.writes.len(), 1);
    }
}

/// Pinned verification for the canonical deterministic repair executor.
pub(crate) async fn verify_repair_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    episode_id: Uuid,
) -> Result<Value, ApiError> {
    repairs::verification::verify_tx(tx, company_id, episode_id).await
}

/// Successful builders hand off to human review; they never become repair completion.
pub(crate) async fn park_repair_builder_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let repair:Option<Uuid>=sqlx::query_scalar("SELECT id FROM company_world_repair_episodes WHERE company_id=$1 AND task_id=$2 AND verifier_run_id IS DISTINCT FROM $3 AND stage NOT IN ('closed','disposition') FOR UPDATE").bind(company_id).bind(task_id).bind(run_id).fetch_optional(&mut **tx).await?;
    if let Some(id) = repair {
        sqlx::query(
            "UPDATE tasks SET requires_human=true,updated_at=now() WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&mut **tx)
        .await?;
        sqlx::query("UPDATE company_world_repair_episodes SET stage=CASE WHEN candidate_version_id IS NULL THEN 'reconciliation_required' WHEN stage='accepted' THEN 'accepted' ELSE 'awaiting_human' END,last_error=CASE WHEN candidate_version_id IS NULL THEN 'Builder finished without a bound regression candidate' ELSE NULL END,updated_at=now() WHERE company_id=$1 AND id=$2").bind(company_id).bind(id).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,'world-repair-coordinator','world_repair_builder_handoff','task',$2,$3,'info','system')").bind(company_id).bind(task_id.to_string()).bind(json!({"episode_id":id,"builder_run_id":run_id,"awaiting_human":true})).execute(&mut **tx).await?;
    }
    Ok(repair.is_some())
}

async fn projection_lock_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO company_world_projection_counters(company_id,next_sequence) VALUES($1,0) ON CONFLICT(company_id) DO NOTHING").bind(company_id).execute(&mut **tx).await.map_err(db)?;
    sqlx::query("SELECT next_sequence FROM company_world_projection_counters WHERE company_id=$1 FOR UPDATE").bind(company_id).fetch_one(&mut **tx).await.map_err(db)?;
    Ok(())
}

/// Call only after the canonical task lock. Serializes closure with failure/head producers.
pub(crate) async fn lock_repair_settlement_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    let repair:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_episodes WHERE company_id=$1 AND task_id=$2)").bind(company_id).bind(task_id).fetch_one(&mut **tx).await?;
    if repair {
        world_lock_tx(tx, company_id)
            .await
            .map_err(|e| sqlx::Error::Protocol(format!("repair settlement lock: {}", e.1 .0)))?;
        sqlx::query("SELECT id FROM company_world_repair_episodes WHERE company_id=$1 AND task_id=$2 ORDER BY id FOR UPDATE").bind(company_id).bind(task_id).fetch_all(&mut **tx).await?;
    }
    Ok(())
}

async fn resolve_repair_builder_task(
    state: &ConsoleState,
    c: Uuid,
    h: &HeaderMap,
    bound: Option<&super::run_capability_actions::VerifiedBoundMcpContext>,
) -> Result<Option<Uuid>, ApiError> {
    if let Some(bound) = bound {
        if bound.company_id != c {
            return Err(refuse(
                StatusCode::FORBIDDEN,
                "repair_run_mismatch",
                "bound company differs",
            ));
        }
        return Ok(bound.task_id);
    }
    let mut tx = read_tx(pool(state)?, c, h).await?;
    let p = principal_tx(&mut tx, c, h).await?;
    if p.kind != PrincipalKind::Agent {
        return Ok(None);
    }
    let tasks:Vec<Uuid>=sqlx::query_scalar("SELECT r.task_id FROM agent_runs r JOIN company_world_repair_episodes e ON e.company_id=r.company_id AND e.task_id=r.task_id JOIN tasks t ON t.company_id=r.company_id AND t.id=r.task_id WHERE r.company_id=$1 AND r.company_agent_id=$2 AND r.status='running' AND r.external_system IN ('hsm','hsm_auto','external_adapter') AND COALESCE(r.meta->>'execution_backend','')<>'world_verifier' AND t.state='in_progress' AND t.checked_out_by=$3 AND t.checked_out_until>now() AND e.stage NOT IN ('closed','disposition')").bind(c).bind(p.principal_id).bind(&p.actor).fetch_all(&mut *tx).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    if tasks.len() > 1 {
        return Err(refuse(
            StatusCode::CONFLICT,
            "repair_run_ambiguous",
            "unique native repair builder required",
        ));
    }
    Ok(tasks.first().copied())
}

/// Called by the human review lane after its deliberate generation change.
pub(crate) async fn review_repair_reproduction_tx(
    tx: &mut Transaction<'_, Postgres>,
    c: Uuid,
    id: Uuid,
    actor: &str,
    reason: &str,
    governance: &Value,
) -> Result<Value, ApiError> {
    world_lock_tx(tx, c).await?;
    let generation:i64=sqlx::query_scalar("SELECT generation FROM company_world_repair_episodes WHERE company_id=$1 AND id=$2 FOR UPDATE").bind(c).bind(id).fetch_one(&mut **tx).await.map_err(db)?;
    let heads = load_heads_tx(tx, c).await?;
    let snapshot=json!(heads.iter().map(|h|json!({"name":h.name,"version_id":h.version_id,"source":h.source,"examples":h.examples})).collect::<Vec<_>>());
    let review = Uuid::new_v4();
    let digest = sha256_hex(&serde_json::to_vec(&snapshot).map_err(db)?);
    let receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        c,
        actor,
        "authored_world_repair_reproduction_reviewed",
        "world_repair",
        &id.to_string(),
        json!({"review_id":review,"generation":generation,"heads_sha256":digest,"reason":reason}),
        governance,
    )
    .await?;
    sqlx::query("INSERT INTO company_world_repair_reproduction_reviews(id,company_id,episode_id,generation,heads,reason,decided_by,receipt_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(review).bind(c).bind(id).bind(generation).bind(snapshot).bind(reason).bind(actor).bind(receipt).execute(&mut **tx).await.map_err(db)?;
    sqlx::query("UPDATE company_world_repair_episodes SET candidate_version_id=NULL,regression_index=NULL,verification_id=NULL,verifier_run_id=NULL,updated_at=now() WHERE company_id=$1 AND id=$2").bind(c).bind(id).execute(&mut **tx).await.map_err(db)?;
    Ok(
        json!({"review_id":review,"receipt_id":receipt,"generation":generation,"heads_sha256":digest}),
    )
}
