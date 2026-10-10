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

use super::run_status::RunStatus;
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
    // Frozen state, DOM summaries, and golden labels are company data; the
    // transport bearer alone does not bind this read to the company.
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
    let run_status: Option<String> = match snapshot
        .get("run_id")
        .and_then(Value::as_str)
        .and_then(|run_id| Uuid::parse_str(run_id).ok())
    {
        Some(run_id) => {
            sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(run_id)
                .fetch_optional(pool)
                .await
                .map_err(internal)?
        }
        None => None,
    };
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
        "terminal_outcome": replay_terminal_outcome(run_status.as_deref()),
    }))
}

/// The outcome a replay reports is the one its run actually reached.
///
/// A snapshot row records no outcome of its own, so the source is the linked
/// `agent_runs.status`, and only once [`RunStatus::is_finished`] says that run
/// is over. A snapshot with no run, or whose run is still live, reports `None`
/// (JSON `null`, "unknown") — never an assumed success that an eval, GEPA, or
/// promotion gate would score as a pass.
fn replay_terminal_outcome(run_status: Option<&str>) -> Option<&'static str> {
    run_status
        .and_then(RunStatus::parse)
        .filter(|status| status.is_finished())
        .map(RunStatus::as_str)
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

    #[test]
    fn replay_outcome_is_the_finished_run_status_or_unknown() {
        assert_eq!(replay_terminal_outcome(Some("success")), Some("success"));
        assert_eq!(replay_terminal_outcome(Some("error")), Some("error"));
        assert_eq!(
            replay_terminal_outcome(Some("cancelled")),
            Some("cancelled")
        );
        assert_eq!(replay_terminal_outcome(Some("waiting")), Some("waiting"));
        // A live, parked, or settling run has not reached an outcome yet.
        assert_eq!(replay_terminal_outcome(Some("running")), None);
        assert_eq!(replay_terminal_outcome(Some("deferred")), None);
        assert_eq!(replay_terminal_outcome(Some("settlement_pending")), None);
        // No linked run means the outcome is unknown, not assumed.
        assert_eq!(replay_terminal_outcome(None), None);
    }

    /// Seeds an active company agent with a principal token and returns the
    /// headers that authenticate as it.
    async fn read_principal_headers(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        name: &str,
    ) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("seed principal");
        let token = format!("hsmp_snapshot_read_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        headers
    }

    async fn seed_company(pool: &sqlx::PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    fn snapshot_body(workflow: &str, run_id: Option<Uuid>) -> CreateSnapshotBody {
        CreateSnapshotBody {
            task_id: None,
            run_id,
            workflow: Some(workflow.into()),
            source_system: Some("browser".into()),
            state: json!({"step": workflow}),
            dom_summary: Some("frozen dom".into()),
            screenshot_ref: None,
            golden_labels: json!({}),
            metadata: json!({}),
        }
    }

    fn created_snapshot_id(created: &Value) -> Uuid {
        Uuid::parse_str(created["snapshot"]["id"].as_str().expect("snapshot id"))
            .expect("snapshot uuid")
    }

    /// Frozen state and golden labels are company data: the shared transport
    /// bearer alone must not read them, only a principal of this company may.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn snapshot_reads_require_a_principal_of_this_company(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "snapshot-read").await;
        let other_company_id = seed_company(&pool, "snapshot-read-other").await;
        let created = snapshot_create_inner(&pool, company_id, snapshot_body("read", None))
            .await
            .expect("seed snapshot");
        let snapshot_id = created_snapshot_id(&created);
        let own = read_principal_headers(&pool, company_id, "snapshot-reader").await;
        let foreign = read_principal_headers(&pool, other_company_id, "foreign-reader").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-snapshot-read"),
            Some(pool.clone()),
        );
        let query = || ListSnapshotsQuery {
            workflow: None,
            source_system: None,
            hash: None,
            limit: None,
        };

        for headers in [HeaderMap::new(), foreign] {
            let listed = list_snapshots(
                State(state.clone()),
                Path(company_id),
                Query(query()),
                headers.clone(),
            )
            .await
            .expect_err("snapshot listing needs a principal of this company");
            assert_eq!(listed.0, StatusCode::UNAUTHORIZED);
            let fetched = get_snapshot(
                State(state.clone()),
                Path((company_id, snapshot_id)),
                headers.clone(),
            )
            .await
            .expect_err("snapshot read needs a principal of this company");
            assert_eq!(fetched.0, StatusCode::UNAUTHORIZED);
            let replayed = replay_snapshot(
                State(state.clone()),
                Path((company_id, snapshot_id)),
                headers,
            )
            .await
            .expect_err("snapshot replay needs a principal of this company");
            assert_eq!(replayed.0, StatusCode::UNAUTHORIZED);
        }

        let Json(listing) = list_snapshots(
            State(state.clone()),
            Path(company_id),
            Query(query()),
            own.clone(),
        )
        .await
        .expect("a principal of this company lists its snapshots");
        assert_eq!(listing["count"], 1);
        get_snapshot(
            State(state.clone()),
            Path((company_id, snapshot_id)),
            own.clone(),
        )
        .await
        .expect("a principal of this company reads its snapshot");
        replay_snapshot(State(state), Path((company_id, snapshot_id)), own)
            .await
            .expect("a principal of this company replays its snapshot");
    }

    /// A replay of a snapshot whose run failed must say so; one with no run
    /// has no known outcome. Neither may be reported as a success.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn replay_reports_the_outcome_its_run_reached(pool: sqlx::PgPool) {
        let company_id = seed_company(&pool, "snapshot-replay-outcome").await;
        let failed_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,started_at,finished_at) VALUES($1,'error',now()-interval '1 minute',now()) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed failed run");
        let from_failed_run = snapshot_create_inner(
            &pool,
            company_id,
            snapshot_body("failed-run", Some(failed_run)),
        )
        .await
        .expect("snapshot of the failed run");
        let unlinked = snapshot_create_inner(&pool, company_id, snapshot_body("no-run", None))
            .await
            .expect("snapshot without a run");

        let replay =
            snapshot_replay_inner(&pool, company_id, created_snapshot_id(&from_failed_run))
                .await
                .expect("replay the failed run's snapshot");
        assert_eq!(replay["terminal_outcome"], "error");

        let replay = snapshot_replay_inner(&pool, company_id, created_snapshot_id(&unlinked))
            .await
            .expect("replay the unlinked snapshot");
        assert!(
            replay["terminal_outcome"].is_null(),
            "an unknown outcome is null, never an assumed success"
        );
    }
}
