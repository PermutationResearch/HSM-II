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

    let rows = sqlx::query_as::<_, DreamMemoryRow>(
        r#"SELECT id, title, kind, artifact_type, summary_l0, summary_l1, context_key, tags,
                  created_at::text
           FROM company_memory_entries WHERE company_id = $1
             AND (artifact_type IN ('episodic_summary','reflection','dream')
                  OR tags::text ILIKE '%dream%' OR tags::text ILIKE '%episodic%'
                  OR context_key ILIKE 'dream:%')
           ORDER BY created_at DESC LIMIT $2"#,
    )
    .bind(company_id)
    .bind(lim)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    Ok(Json(json!({
        "company_id": company_id,
        "dreams": rows,
        "count": rows.len(),
        "generated_at": chrono::Utc::now().to_rfc3339(),
    })))
}

/// Nightly-style aggregate: persona completion rates → episodic dream memory + governance snapshot.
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
        let body = serde_json::to_string_pretty(&weights).unwrap_or_else(|_| "[]".into());
        // Compare what the sink stores, not the raw payload.
        let body = super::memory_arbitrator::canonical_memory_body(&body);
        let title = format!(
            "Dream routing snapshot · {}",
            chrono::Utc::now().format("%Y-%m-%d")
        );
        // Idempotency guard. This tick runs many times a day and, before this
        // check, appended a memory row and a governance event on every run
        // even when nothing changed: by 2026-09-15 the shared database held
        // 182,108 "Dream routing snapshot" memory rows (99.8% of all company
        // memory, 337 distinct bodies) and 335,348 dream_routing_snapshot
        // governance events (81% of the ledger). The arbitrator merges exact
        // duplicates since 2026-08-04, but the governance event was still
        // written per tick. A snapshot and its event are written only when
        // today's title+body for this company is not already recorded.
        if dream_snapshot_already_recorded(pool, company_id, &title, &body).await? {
            continue;
        }
        let mem_req = super::memory_arbitrator::MemoryWriteRequest::dream_episodic(
            company_id,
            title,
            body,
            vec!["dream".into(), "routing".into()],
            "dream_routing_tick",
        );
        // A refused write (budget, quarantine, denial) must not leave a
        // governance event claiming a snapshot that does not exist, and must
        // not be retried into the ledger on every tick.
        if let Err(error) = super::memory_arbitrator::write_memory(pool, mem_req).await {
            tracing::warn!(
                target: "hsm_dream_routing",
                %company_id,
                %error,
                "dream routing snapshot memory write refused; governance event skipped"
            );
            continue;
        }
        if let Err(error) = sqlx::query(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, 'dream_routing_tick', 'dream_routing_snapshot', 'company', $2, $3, 'info')"#,
        )
        .bind(company_id)
        .bind(company_id.to_string())
        .bind(sqlx::types::Json(json!({ "persona_weights": weights })))
        .execute(pool)
        .await
        {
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

/// True when an identical dream routing snapshot (same company, same day title,
/// same body) already exists, so the tick must not append another copy.
async fn dream_snapshot_already_recorded(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    title: &str,
    body: &str,
) -> Result<bool, sqlx::Error> {
    let exists: Option<i32> = sqlx::query_scalar(
        r#"SELECT 1
           FROM company_memory_entries_stored
           WHERE company_id = $1
             AND source = 'dream_engine'
             AND title = $2
             AND md5(coalesce(body, '')) = md5($3)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(title)
    .bind(body)
    .fetch_optional(pool)
    .await?;
    Ok(exists.is_some())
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

    async fn snapshot_counts(pool: &PgPool, company_id: Uuid) -> (i64, i64) {
        let memory: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_memory_entries_stored WHERE company_id=$1 AND source='dream_engine'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("count memory rows");
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='dream_routing_snapshot'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("count governance events");
        (memory, events)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn dream_routing_tick_records_an_unchanged_snapshot_once(pool: PgPool) {
        let company_id = seed_company(&pool, "dream-idempotent").await;
        seed_persona_tasks(&pool, company_id, "ops", 1).await;

        for _ in 0..3 {
            dream_routing_tick(&pool).await.expect("tick");
        }

        assert_eq!(
            snapshot_counts(&pool, company_id).await,
            (1, 1),
            "three ticks over unchanged stats must leave one memory row and one governance event"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn dream_routing_tick_records_a_changed_snapshot_again(pool: PgPool) {
        let company_id = seed_company(&pool, "dream-changed").await;
        seed_persona_tasks(&pool, company_id, "ops", 1).await;
        dream_routing_tick(&pool).await.expect("first tick");

        seed_persona_tasks(&pool, company_id, "research", 10).await;
        dream_routing_tick(&pool).await.expect("second tick");
        dream_routing_tick(&pool).await.expect("third tick");

        assert_eq!(
            snapshot_counts(&pool, company_id).await,
            (2, 2),
            "a changed routing table is a new snapshot; repeating it is not"
        );
    }
}
