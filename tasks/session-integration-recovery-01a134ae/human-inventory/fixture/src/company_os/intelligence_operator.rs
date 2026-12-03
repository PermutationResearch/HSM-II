//! Operator-facing attentions and episodic dreams on the task/memory graph.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

#[derive(Deserialize)]
struct LimitQuery {
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    40
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct AttentionTaskRow {
    id: Uuid,
    title: String,
    state: String,
    priority: i32,
    owner_persona: Option<String>,
    goal_id: Option<Uuid>,
    updated_at: String,
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct AttentionMemoryRow {
    id: Uuid,
    title: Option<String>,
    kind: String,
    artifact_type: Option<String>,
    summary_l0: Option<String>,
    tags: sqlx::types::Json<Value>,
    updated_at: String,
}

async fn get_attentions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<LimitQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let lim = q.limit.clamp(5, 120);

    let tasks = sqlx::query_as::<_, AttentionTaskRow>(
        r#"SELECT id, title, state, priority, owner_persona, goal_id, updated_at::text
           FROM tasks WHERE company_id = $1
             AND state NOT IN ('done','closed','cancelled')
             AND (requires_human OR state IN ('waiting_admin','blocked') OR priority >= 80)
           ORDER BY priority DESC, updated_at DESC LIMIT $2"#,
    )
    .bind(company_id)
    .bind(lim)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let memory = sqlx::query_as::<_, AttentionMemoryRow>(
        r#"SELECT id, title, kind, artifact_type, summary_l0, tags, updated_at::text
           FROM company_memory_entries WHERE company_id = $1
             AND (artifact_type IN ('insight','playbook','runbook','cxo_brief')
                  OR tags::text ILIKE '%attention%' OR tags::text ILIKE '%operator%')
           ORDER BY updated_at DESC LIMIT $2"#,
    )
    .bind(company_id)
    .bind(lim)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    Ok(Json(json!({
        "company_id": company_id,
        "tasks": tasks,
        "memory": memory,
        "generated_at": chrono::Utc::now().to_rfc3339(),
    })))
}

#[derive(sqlx::FromRow, serde::Serialize)]
struct DreamMemoryRow {
    id: Uuid,
    title: Option<String>,
    kind: String,
    artifact_type: Option<String>,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
    context_key: Option<String>,
    tags: sqlx::types::Json<Value>,
    created_at: String,
}

async fn get_dreams(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<LimitQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let lim = q.limit.clamp(5, 80);
    let rows = recent_dreams(pool, company_id, lim).await.map_err(db_err)?;

    Ok(Json(json!({
        "company_id": company_id,
        "dreams": rows,
        "count": rows.len(),
        "generated_at": chrono::Utc::now().to_rfc3339(),
    })))
}

/// Episodic dream memories plus the routing snapshots recorded in the governance
/// ledger, newest first. Routing snapshots are derived task statistics, so they
/// are read from their ledger events rather than stored as memory.
async fn recent_dreams(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<DreamMemoryRow>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct RoutingSnapshotEvent {
        id: Uuid,
        payload: sqlx::types::Json<Value>,
        created_on: String,
        created_at: String,
    }

    let mut rows = sqlx::query_as::<_, DreamMemoryRow>(
        r#"SELECT id, title, kind, artifact_type, summary_l0, summary_l1, context_key, tags,
                  created_at::text
           FROM company_memory_entries WHERE company_id = $1
             AND (artifact_type IN ('episodic_summary','reflection','dream')
                  OR tags::text ILIKE '%dream%' OR tags::text ILIKE '%episodic%'
                  OR context_key ILIKE 'dream:%')
           ORDER BY created_at DESC LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let snapshots = sqlx::query_as::<_, RoutingSnapshotEvent>(
        r#"SELECT id, payload, to_char(created_at, 'YYYY-MM-DD') AS created_on,
                  created_at::text AS created_at
           FROM governance_events
           WHERE company_id = $1 AND action = 'dream_routing_snapshot'
           ORDER BY created_at DESC LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    rows.extend(snapshots.into_iter().map(|event| DreamMemoryRow {
        id: event.id,
        title: Some(format!("Dream routing snapshot · {}", event.created_on)),
        kind: "routing_snapshot".into(),
        artifact_type: Some("dream".into()),
        summary_l0: routing_snapshot_summary(&event.payload.0),
        summary_l1: None,
        context_key: Some("dream:routing".into()),
        tags: sqlx::types::Json(json!(["dream", "routing"])),
        created_at: event.created_at,
    }));
    // Both sources render `created_at::text` in the same session time zone.
    rows.sort_by(|left, right| right.created_at.cmp(&left.created_at));
    rows.truncate(usize::try_from(limit).unwrap_or(0));
    Ok(rows)
}

/// One line per persona, e.g. `ops 0.75 · research 0.50`.
fn routing_snapshot_summary(payload: &Value) -> Option<String> {
    let weights = payload.get("persona_weights")?.as_array()?;
    let parts: Vec<String> = weights
        .iter()
        .filter_map(|weight| {
            let persona = weight.get("owner_persona")?.as_str()?;
            let value = weight.get("routing_weight")?.as_f64()?;
            Some(format!("{persona} {value:.2}"))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Content digest of a persona routing table; unchanged stats give the same digest.
fn routing_snapshot_digest(weights: &[Value]) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(weights).unwrap_or_default();
    format!("sha256:{:x}", Sha256::digest(&bytes))
}

/// Nightly-style aggregate: persona completion rates → a governance routing snapshot.
///
/// The snapshot is derived from `tasks`, so it is recorded only as a
/// `dream_routing_snapshot` governance event, and only when it differs from the
/// company's latest recorded snapshot. It is deliberately not memory: through
/// the memory arbitrator it became 182,108 duplicate memory rows by 2026-09-15
/// (99.8% of company memory), and once dream writes required evidence review
/// (e118c56a) every 15 s tick would have left a permanent quarantine row and
/// admission receipt that no reviewer could ever settle.
pub async fn dream_routing_tick(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct PersonaStat {
        company_id: Uuid,
        owner_persona: Option<String>,
        done_count: i64,
        open_count: i64,
    }
    let stats = sqlx::query_as::<_, PersonaStat>(
        r#"SELECT company_id,
                  owner_persona,
                  COUNT(*) FILTER (WHERE state IN ('done','closed'))::bigint AS done_count,
                  COUNT(*) FILTER (WHERE state NOT IN ('done','closed','cancelled'))::bigint AS open_count
           FROM tasks
           WHERE owner_persona IS NOT NULL AND owner_persona <> ''
             AND updated_at >= NOW() - INTERVAL '7 days'
           GROUP BY company_id, owner_persona
           HAVING COUNT(*) >= 3
           ORDER BY done_count DESC
           LIMIT 200"#,
    )
    .fetch_all(pool)
    .await?;

    let mut by_company: std::collections::HashMap<Uuid, Vec<Value>> =
        std::collections::HashMap::new();
    for s in stats {
        let persona = s.owner_persona.unwrap_or_default();
        let weight = if s.done_count + s.open_count > 0 {
            s.done_count as f64 / (s.done_count + s.open_count) as f64
        } else {
            0.5
        };
        by_company.entry(s.company_id).or_default().push(json!({
            "owner_persona": persona,
            "done_count": s.done_count,
            "open_count": s.open_count,
            "routing_weight": weight,
        }));
    }

    for (company_id, mut weights) in by_company {
        // The stats query orders by done_count only, so ties would reshuffle
        // personas between ticks and give an unchanged snapshot a new body.
        weights.sort_by(|left, right| {
            left["owner_persona"]
                .as_str()
                .cmp(&right["owner_persona"].as_str())
        });
        if let Err(error) = record_routing_snapshot(pool, company_id, &weights).await {
            tracing::warn!(
                target: "hsm_dream_routing",
                %company_id,
                %error,
                "dream routing snapshot governance event not recorded"
            );
        }
    }
    Ok(())
}

/// Append a `dream_routing_snapshot` event unless the company's latest one
/// already carries the same digest. The transaction lock serializes ticks from
/// several `hsm_console` processes sharing one database.
async fn record_routing_snapshot(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    weights: &[Value],
) -> Result<bool, sqlx::Error> {
    let snapshot_sha256 = routing_snapshot_digest(weights);
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("dream_routing_snapshot:{company_id}"))
        .execute(&mut *tx)
        .await?;
    let latest: Option<Option<String>> = sqlx::query_scalar(
        r#"SELECT payload->>'snapshot_sha256'
           FROM governance_events
           WHERE company_id = $1 AND action = 'dream_routing_snapshot'
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?;
    if latest.flatten().as_deref() == Some(snapshot_sha256.as_str()) {
        tx.rollback().await?;
        return Ok(false);
    }
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'dream_routing_tick', 'dream_routing_snapshot', 'company', $2, $3, 'info')"#,
    )
    .bind(company_id)
    .bind(company_id.to_string())
    .bind(sqlx::types::Json(json!({
        "persona_weights": weights,
        "snapshot_sha256": snapshot_sha256,
    })))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/intelligence/attentions",
            get(get_attentions),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/dreams",
            get(get_dreams),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    /// Three recently updated tasks for one persona: the minimum the stats
    /// query needs (HAVING COUNT(*) >= 3) to produce a routing weight.
    async fn seed_persona_tasks(pool: &PgPool, company_id: Uuid, persona: &str, from: i32) {
        for offset in 0..3 {
            sqlx::query(
                r#"INSERT INTO tasks (company_id, title, state, owner_persona, display_number)
                   VALUES ($1, $2, 'done', $3, $4)"#,
            )
            .bind(company_id)
            .bind(format!("{persona} task {offset}"))
            .bind(persona)
            .bind(from + offset)
            .execute(pool)
            .await
            .expect("seed task");
        }
    }

    async fn count(pool: &PgPool, sql: &str, company_id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"))
    }

    /// (memory-side rows, routing snapshot events). Memory-side rows are dream
    /// memory, quarantined candidates and admission receipts: the tick must
    /// write none of them.
    async fn snapshot_counts(pool: &PgPool, company_id: Uuid) -> (i64, i64) {
        let memory_side = count(
            pool,
            "SELECT count(*) FROM company_memory_entries_stored WHERE company_id=$1 AND source='dream_engine'",
            company_id,
        )
        .await
            + count(
                pool,
                "SELECT count(*) FROM company_memory_quarantine WHERE company_id=$1",
                company_id,
            )
            .await
            + count(
                pool,
                "SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1",
                company_id,
            )
            .await;
        let events = count(
            pool,
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='dream_routing_snapshot'",
            company_id,
        )
        .await;
        (memory_side, events)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dream_routing_tick_records_an_unchanged_snapshot_once(pool: PgPool) {
        let company_id = seed_company(&pool, "dream-idempotent").await;
        seed_persona_tasks(&pool, company_id, "ops", 1).await;

        for _ in 0..3 {
            dream_routing_tick(&pool).await.expect("tick");
        }

        assert_eq!(
            snapshot_counts(&pool, company_id).await,
            (0, 1),
            "three ticks over unchanged stats must leave one governance event and no memory, \
             quarantine or admission rows"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dream_routing_tick_records_a_changed_snapshot_again(pool: PgPool) {
        let company_id = seed_company(&pool, "dream-changed").await;
        seed_persona_tasks(&pool, company_id, "ops", 1).await;
        dream_routing_tick(&pool).await.expect("first tick");

        seed_persona_tasks(&pool, company_id, "research", 10).await;
        dream_routing_tick(&pool).await.expect("second tick");
        dream_routing_tick(&pool).await.expect("third tick");

        assert_eq!(
            snapshot_counts(&pool, company_id).await,
            (0, 2),
            "a changed routing table is a new snapshot; repeating it is not"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dreams_list_the_recorded_routing_snapshot(pool: PgPool) {
        let company_id = seed_company(&pool, "dream-listed").await;
        seed_persona_tasks(&pool, company_id, "ops", 1).await;
        dream_routing_tick(&pool).await.expect("tick");

        let dreams = recent_dreams(&pool, company_id, 10).await.expect("dreams");
        let snapshot = dreams
            .iter()
            .find(|row| row.kind == "routing_snapshot")
            .expect("the routing snapshot event is listed as a dream");
        assert_eq!(snapshot.summary_l0.as_deref(), Some("ops 1.00"));
        assert_eq!(snapshot.artifact_type.as_deref(), Some("dream"));
    }
}
