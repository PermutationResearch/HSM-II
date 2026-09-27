//! Native snapshot artifact service.
//!
//! Stores frozen workflow/browser/tool state with deterministic hash + version metadata
//! and serves replay envelopes for evals, GEPA, and promotion gates.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/snapshots",
            get(list_snapshots).post(create_snapshot),
        )
        .route(
            "/api/company/companies/:company_id/snapshots/:snapshot_id",
            get(get_snapshot),
        )
        .route(
            "/api/company/companies/:company_id/snapshots/:snapshot_id/replay",
            get(replay_snapshot),
        )
}

#[derive(Debug, Deserialize, Clone)]
pub struct CreateSnapshotBody {
    #[serde(default)]
    pub task_id: Option<Uuid>,
    #[serde(default)]
    pub run_id: Option<Uuid>,
    #[serde(default)]
    pub workflow: Option<String>,
    #[serde(default)]
    pub source_system: Option<String>,
    #[serde(default)]
    pub state: Value,
    #[serde(default)]
    pub dom_summary: Option<String>,
    #[serde(default)]
    pub screenshot_ref: Option<String>,
    #[serde(default)]
    pub golden_labels: Value,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ListSnapshotsQuery {
    #[serde(default)]
    pub workflow: Option<String>,
    #[serde(default)]
    pub source_system: Option<String>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

fn clean_opt(input: Option<String>) -> String {
    input.unwrap_or_default().trim().to_string()
}

pub fn snapshot_hash(
    workflow: &str,
    source_system: &str,
    state: &Value,
    dom_summary: Option<&str>,
    screenshot_ref: Option<&str>,
    golden_labels: &Value,
    metadata: &Value,
) -> String {
    let canonical = json!({
        "workflow": workflow,
        "source_system": source_system,
        "state": state,
        "dom_summary": dom_summary,
        "screenshot_ref": screenshot_ref,
        "golden_labels": golden_labels,
        "metadata": metadata,
    });
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// NIF: `snapshot_create/2` → thin adapter over this function.
/// Transaction-bound core of `snapshot_create_inner`. The `verify_company` precheck is NOT
/// part of it: that read stays with the caller and runs before the transaction opens, so a
/// handler holding this transaction never needs a second pool connection.
pub async fn snapshot_create_inner_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    body: CreateSnapshotBody,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let workflow = clean_opt(body.workflow);
    let source_system = clean_opt(body.source_system);
    let state = if body.state.is_null() {
        json!({})
    } else {
        body.state
    };
    let golden_labels = if body.golden_labels.is_null() {
        json!({})
    } else {
        body.golden_labels
    };
    let metadata = if body.metadata.is_null() {
        json!({})
    } else {
        body.metadata
    };
    let hash = snapshot_hash(
        &workflow,
        &source_system,
        &state,
        body.dom_summary.as_deref(),
        body.screenshot_ref.as_deref(),
        &golden_labels,
        &metadata,
    );

    // Serialize concurrent creates for the same (company, workflow, source_system):
    // without this, two concurrent MAX(version)+1 reads can compute the same next
    // version and the loser fails on the unique index with a raw 23505 instead of
    // being serialized cleanly. The lock is transaction-scoped and released on
    // commit/rollback, so the second caller simply waits, then sees the first
    // caller's committed version and computes the next one correctly.
    let version_lock_key = format!("{company_id}:{workflow}:{source_system}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind("snapshot_version")
        .bind(&version_lock_key)
        .execute(&mut **tx)
        .await
        .map_err(internal)?;

    let version: i32 = sqlx::query_scalar(
        r#"SELECT COALESCE(MAX(version), 0) + 1
           FROM company_snapshots
           WHERE company_id = $1 AND workflow = $2 AND source_system = $3"#,
    )
    .bind(company_id)
    .bind(&workflow)
    .bind(&source_system)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;

    let row: SqlxJson<Value> = sqlx::query_scalar(
        r#"INSERT INTO company_snapshots
           (company_id, task_id, run_id, workflow, source_system, version, hash,
            state, dom_summary, screenshot_ref, golden_labels, metadata)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           ON CONFLICT (company_id, hash) DO UPDATE SET
             metadata = company_snapshots.metadata || EXCLUDED.metadata
           RETURNING row_to_json(company_snapshots)::jsonb"#,
    )
    .bind(company_id)
    .bind(body.task_id)
    .bind(body.run_id)
    .bind(&workflow)
    .bind(&source_system)
    .bind(version)
    .bind(&hash)
    .bind(SqlxJson(&state))
    .bind(body.dom_summary.as_deref())
    .bind(body.screenshot_ref.as_deref())
    .bind(SqlxJson(&golden_labels))
    .bind(SqlxJson(&metadata))
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(json!({
        "schema": "hsm.company_os.snapshot_service.create.v1",
        "snapshot": row.0,
        "hash": hash,
        "version": version,
    }))
}

pub async fn snapshot_create_inner(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    body: CreateSnapshotBody,
) -> Result<Value, (StatusCode, Json<Value>)> {
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    let snapshot = snapshot_create_inner_tx(&mut tx, company_id, body).await?;
    tx.commit().await.map_err(internal)?;
    Ok(snapshot)
}

async fn create_snapshot(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CreateSnapshotBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    // Read-only precheck before the transaction opens, so the handler never needs a second
    // connection while holding one.
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let snapshot = snapshot_create_inner_tx(&mut tx, company_id, body).await?;
    let hash = snapshot
        .get("hash")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "snapshot_created",
        "company_snapshot",
        hash,
        json!({
            "hash": hash,
            "version": snapshot.get("version"),
            "workflow": snapshot
                .get("snapshot")
                .and_then(|row| row.get("workflow")),
            "source_system": snapshot
                .get("snapshot")
                .and_then(|row| row.get("source_system")),
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(snapshot))
}

/// NIF: `snapshot_list/2`
pub async fn snapshot_list_inner(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    q: ListSnapshotsQuery,
) -> Result<Value, (StatusCode, Json<Value>)> {
    verify_company(pool, company_id).await?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let workflow = q.workflow.unwrap_or_default();
    let source_system = q.source_system.unwrap_or_default();
    let hash = q.hash.unwrap_or_default();
    let rows = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(s)::jsonb
           FROM company_snapshots s
           WHERE s.company_id = $1
             AND ($2::text = '' OR s.workflow = $2)
             AND ($3::text = '' OR s.source_system = $3)
             AND ($4::text = '' OR s.hash = $4)
           ORDER BY s.created_at DESC
           LIMIT $5"#,
    )
    .bind(company_id)
    .bind(workflow)
    .bind(source_system)
    .bind(hash)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    let snapshots: Vec<Value> = rows.into_iter().map(|r| r.0).collect();
    Ok(json!({
        "schema": "hsm.company_os.snapshot_service.list.v1",
        "snapshots": snapshots,
        "count": snapshots.len(),
    }))
}

async fn list_snapshots(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListSnapshotsQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    snapshot_list_inner(pool, company_id, q).await.map(Json)
}

/// NIF: `snapshot_get/2`
pub async fn snapshot_get_inner(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    verify_company(pool, company_id).await?;
    let row = fetch_snapshot_json(pool, company_id, snapshot_id).await?;
    Ok(json!({
        "schema": "hsm.company_os.snapshot_service.get.v1",
        "snapshot": row,
    }))
}

async fn get_snapshot(
    State(st): State<ConsoleState>,
    Path((company_id, snapshot_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    snapshot_get_inner(pool, company_id, snapshot_id)
        .await
        .map(Json)
}

/// NIF: `snapshot_replay/2`
pub async fn snapshot_replay_inner(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    verify_company(pool, company_id).await?;
    let snapshot = fetch_snapshot_json(pool, company_id, snapshot_id).await?;
    Ok(json!({
        "schema": "hsm.company_os.snapshot_replay.v1",
        "snapshot_id": snapshot_id,
        "company_id": company_id,
        "hash": snapshot.get("hash").cloned().unwrap_or(Value::Null),
        "version": snapshot.get("version").cloned().unwrap_or(Value::Null),
        "workflow": snapshot.get("workflow").cloned().unwrap_or(Value::Null),
        "source_system": snapshot.get("source_system").cloned().unwrap_or(Value::Null),
        "frozen_state": snapshot.get("state").cloned().unwrap_or_else(|| json!({})),
        "dom_summary": snapshot.get("dom_summary").cloned().unwrap_or(Value::Null),
        "screenshot_ref": snapshot.get("screenshot_ref").cloned().unwrap_or(Value::Null),
        "golden_labels": snapshot.get("golden_labels").cloned().unwrap_or_else(|| json!({})),
        // `CreateSnapshotBody` never captures what actually happened when the
        // snapshot was taken, so there is no real outcome to report here.
        // Previously hardcoded to "success" for every replay, which told
        // evals/GEPA/promotion-gate consumers a run succeeded when nothing
        // in this pipeline recorded that; report unknown rather than invent it.
        "terminal_outcome": Value::Null,
    }))
}

async fn replay_snapshot(
    State(st): State<ConsoleState>,
    Path((company_id, snapshot_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    snapshot_replay_inner(pool, company_id, snapshot_id)
        .await
        .map(Json)
}

async fn fetch_snapshot_json(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    snapshot_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let row = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(s)::jsonb
           FROM company_snapshots s
           WHERE s.company_id = $1 AND s.id = $2"#,
    )
    .bind(company_id)
    .bind(snapshot_id)
    .fetch_optional(pool)
    .await
    .map_err(internal)?;
    match row {
        Some(r) => Ok(r.0),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "snapshot not found" })),
        )),
    }
}

fn internal(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_hash_changes_when_state_changes() {
        let a = snapshot_hash(
            "wf",
            "browser",
            &json!({"n":1}),
            None,
            None,
            &json!({}),
            &json!({}),
        );
        let b = snapshot_hash(
            "wf",
            "browser",
            &json!({"n":2}),
            None,
            None,
            &json!({}),
            &json!({}),
        );
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
    }
}
