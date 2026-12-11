//! Bounded, metadata-only context projection for advisory flywheel selection.
//!
//! This module never changes task admission or selector score. It excludes
//! memory/message/run bodies and exposes provenance, freshness, scope, and
//! truncation on every feature so a later promotion-gated model can consume
//! context without becoming authority.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Postgres, Transaction};
// Production paths take the caller's transaction (D1b); only the test helper still
// needs the pool type by name.
#[cfg(test)]
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

const MAX_CONTEXT_ITEMS: i64 = 20;
const MEMORY_FRESH_DAYS: i64 = 30;

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, Deserialize)]
struct ContextQuery {
    task_id: Uuid,
    #[serde(default)]
    agent_ref: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ContextFeature {
    pub kind: &'static str,
    pub source: &'static str,
    pub scope: Value,
    pub freshness: String,
    pub observed_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub confidence: Option<f32>,
    pub confidence_status: String,
    pub truncated: bool,
    pub item_count: usize,
    pub items: Vec<Value>,
    pub exclusions: Value,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SelectorContextProjection {
    pub schema: &'static str,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub agent_ref: Option<String>,
    pub as_of: DateTime<Utc>,
    pub context_digest: String,
    pub advisory_only: bool,
    pub authoritative_for_admission: bool,
    pub promotion_gate: &'static str,
    pub features: Vec<ContextFeature>,
}

#[derive(FromRow)]
struct MemoryRow {
    id: Uuid,
    scope: String,
    company_agent_id: Option<Uuid>,
    source: String,
    artifact_type: String,
    updated_at: DateTime<Utc>,
    valid_to: Option<DateTime<Utc>>,
    policy_version: Option<String>,
    written_by: Option<String>,
    canonical_at: Option<DateTime<Utc>>,
    support_confidence: Option<f32>,
}

fn freshness(observed_at: Option<DateTime<Utc>>, as_of: DateTime<Utc>, ttl: Duration) -> String {
    match observed_at {
        None => "unavailable".into(),
        Some(observed) if observed > as_of => "future_excluded".into(),
        Some(observed) if observed + ttl < as_of => "stale".into(),
        Some(_) => "current".into(),
    }
}

fn bounded<T>(mut rows: Vec<T>) -> (Vec<T>, bool) {
    let truncated = rows.len() > MAX_CONTEXT_ITEMS as usize;
    rows.truncate(MAX_CONTEXT_ITEMS as usize);
    (rows, truncated)
}

fn text_digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

async fn task_and_run_feature(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    agent_ref: Option<&str>,
    as_of: DateTime<Utc>,
) -> Result<ContextFeature, sqlx::Error> {
    let task_runs: Vec<(String, i64, Option<DateTime<Utc>>, Option<f64>)> = sqlx::query_as(
        r#"SELECT status,count(*)::bigint,max(COALESCE(finished_at,started_at)),NULL::float8
           FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND started_at <= $3
             AND (finished_at IS NULL OR finished_at <= $3)
           GROUP BY status ORDER BY status"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(as_of)
    .fetch_all(&mut **tx)
    .await?;
    let agent_outcomes: Vec<(String, i64, Option<DateTime<Utc>>, Option<f64>)> = if let Some(
        agent,
    ) = agent_ref
    {
        sqlx::query_as(
                r#"SELECT CASE WHEN outcome IN ('success','error','timeout','cancelled') THEN outcome ELSE 'other' END,
                          count(*)::bigint,max(created_at),avg(task_quality)::float8
                   FROM agent_run_traces
                   WHERE company_id=$1 AND lower(actor)=lower($2) AND created_at <= $3
                     AND outcome <> 'settlement_pending'
                     AND created_at >= $3 - interval '30 days'
                   GROUP BY 1 ORDER BY 1"#,
            )
            .bind(company_id)
            .bind(agent)
            .bind(as_of)
            .fetch_all(&mut **tx)
            .await?
    } else {
        Vec::new()
    };
    let observed_at = task_runs
        .iter()
        .chain(agent_outcomes.iter())
        .filter_map(|row| row.2)
        .max();
    let items = task_runs
        .into_iter()
        .map(|(outcome, count, last_observed_at, _)| {
            json!({"scope":"task","outcome":outcome,"count":count,"last_observed_at":last_observed_at})
        })
        .chain(agent_outcomes.into_iter().map(
            |(outcome, count, last_observed_at, average_quality)| {
                json!({"scope":"agent_30d","outcome":outcome,"count":count,"last_observed_at":last_observed_at,"average_quality":average_quality})
            },
        ))
        .collect::<Vec<_>>();
    Ok(ContextFeature {
        kind: "task_and_run_outcomes",
        source: "agent_runs+agent_run_traces",
        scope: json!({"company_id":company_id,"task_id":task_id,"agent_ref":agent_ref}),
        freshness: freshness(observed_at, as_of, Duration::days(30)),
        observed_at,
        expires_at: observed_at.map(|value| value + Duration::days(30)),
        confidence: None,
        confidence_status: "not_applicable_observed_facts".into(),
        truncated: false,
        item_count: items.len(),
        items,
        exclusions: json!([
            "run.summary",
            "run.meta",
            "trace.prompt_hash",
            "trace.context_snapshot",
            "trace.error_taxonomy"
        ]),
    })
}

async fn correlated_outcome_feature(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    as_of: DateTime<Utc>,
) -> Result<ContextFeature, sqlx::Error> {
    let rows: Vec<(String, i64, Option<DateTime<Utc>>)> = sqlx::query_as(
        r#"SELECT outcome,count(*)::bigint,max(created_at)
           FROM bead_task_correlations
           WHERE company_id=$1 AND task_id=$2 AND phase='completed' AND created_at <= $3
           GROUP BY outcome ORDER BY outcome"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(as_of)
    .fetch_all(&mut **tx)
    .await?;
    let observed_at = rows.iter().filter_map(|row| row.2).max();
    let items = rows
        .into_iter()
        .map(|(outcome, count, last_observed_at)| {
            json!({"outcome":outcome,"count":count,"last_observed_at":last_observed_at})
        })
        .collect::<Vec<_>>();
    Ok(ContextFeature {
        kind: "correlated_run_outcomes",
        source: "bead_task_correlations",
        scope: json!({"company_id":company_id,"task_id":task_id}),
        freshness: freshness(observed_at, as_of, Duration::days(30)),
        observed_at,
        expires_at: observed_at.map(|value| value + Duration::days(30)),
        confidence: None,
        confidence_status: "receipt_backed_outcome".into(),
        truncated: false,
        item_count: items.len(),
        items,
        exclusions: json!(["provenance", "created_by"]),
    })
}

async fn memory_feature(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    agent_ref: Option<&str>,
    as_of: DateTime<Utc>,
) -> Result<ContextFeature, sqlx::Error> {
    let agent_id: Option<Uuid> = match agent_ref {
        Some(agent) => sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND lower(name)=lower($2) AND status='active'",
        )
        .bind(company_id)
        .bind(agent)
        .fetch_optional(&mut **tx)
        .await?,
        None => None,
    };
    let rows = sqlx::query_as::<_, MemoryRow>(
        r#"SELECT memory.id,memory.scope,memory.company_agent_id,memory.source,memory.artifact_type,
                  memory.updated_at,memory.valid_to,memory.policy_version,memory.written_by,memory.canonical_at,
                  (SELECT avg(edge.confidence)::real FROM memory_edges edge
                   WHERE edge.company_id=memory.company_id AND edge.to_memory_id=memory.id
                     AND edge.relation_type IN ('supports','derives')) AS support_confidence
           FROM company_memory_entries memory
           WHERE memory.company_id=$1 AND memory.is_latest=true
             AND memory.created_at <= $4 AND memory.updated_at <= $4
             AND memory.contains_pii=false
             AND ((memory.entity_type='task' AND memory.entity_id=$2)
               OR memory.scope='shared'
               OR ($3::uuid IS NOT NULL AND memory.scope='agent' AND memory.company_agent_id=$3))
           ORDER BY memory.updated_at DESC,memory.id DESC LIMIT $5"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(agent_id)
    .bind(as_of)
    .bind(MAX_CONTEXT_ITEMS + 1)
    .fetch_all(&mut **tx)
    .await?;
    let sensitive_excluded: i64 = sqlx::query_scalar(
        r#"SELECT count(*)::bigint FROM company_memory_entries memory
           WHERE memory.company_id=$1 AND memory.is_latest=true AND memory.created_at <= $4
             AND memory.contains_pii=true
             AND ((memory.entity_type='task' AND memory.entity_id=$2)
               OR memory.scope='shared'
               OR ($3::uuid IS NOT NULL AND memory.scope='agent' AND memory.company_agent_id=$3))"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(agent_id)
    .bind(as_of)
    .fetch_one(&mut **tx)
    .await?;
    let (rows, truncated) = bounded(rows);
    let observed_at = rows.iter().map(|row| row.updated_at).max();
    let confidence_values: Vec<f32> = rows
        .iter()
        .filter_map(|row| row.support_confidence)
        .collect();
    let confidence = (!confidence_values.is_empty())
        .then(|| confidence_values.iter().copied().sum::<f32>() / confidence_values.len() as f32);
    let items = rows
        .into_iter()
        .map(|row| {
            let item_freshness = if row.valid_to.is_some_and(|until| until <= as_of)
                || row.updated_at + Duration::days(MEMORY_FRESH_DAYS) < as_of
            {
                "stale"
            } else {
                "current"
            };
            json!({
                "memory_id":row.id,
                "scope":row.scope,
                "company_agent_id":row.company_agent_id,
                "source_digest":text_digest(&row.source),
                "source_status":if row.source.trim().is_empty() {"missing"} else {"recorded_hashed"},
                "artifact_type":row.artifact_type,
                "updated_at":row.updated_at,
                "valid_to":row.valid_to,
                "freshness":item_freshness,
                "policy_version_present":row.policy_version.as_deref().is_some_and(|value| !value.trim().is_empty()),
                "written_by_present":row.written_by.as_deref().is_some_and(|value| !value.trim().is_empty()),
                "canonical":row.canonical_at.is_some(),
                "confidence":row.support_confidence,
                "confidence_status":if row.support_confidence.is_some() {"support_edge_average"} else {"not_recorded"},
            })
        })
        .collect::<Vec<_>>();
    Ok(ContextFeature {
        kind: "memory_provenance",
        source: "company_memory_entries+memory_edges",
        scope: json!({"company_id":company_id,"task_id":task_id,"agent_ref":agent_ref}),
        freshness: {
            let stale_count = items
                .iter()
                .filter(|item| item["freshness"] == "stale")
                .count();
            if stale_count > 0 && stale_count < items.len() {
                // Only a subset of memory rows are stale: a genuine blend.
                "mixed".into()
            } else if stale_count > 0 {
                // Every memory row is stale; "mixed" would wrongly imply
                // some current content is present.
                "stale".into()
            } else {
                freshness(observed_at, as_of, Duration::days(MEMORY_FRESH_DAYS))
            }
        },
        observed_at,
        expires_at: observed_at.map(|value| value + Duration::days(MEMORY_FRESH_DAYS)),
        confidence,
        confidence_status: if confidence.is_some() {
            "bounded_support_edge_average".into()
        } else {
            "not_recorded".into()
        },
        truncated,
        item_count: items.len(),
        items,
        exclusions: json!({
            "fields":["title","body","redacted_body","summary_l0","summary_l1","tags","source_uri","source_range"],
            "sensitive_rows":sensitive_excluded,
        }),
    })
}

fn task_required_skills(capability_refs: &Value) -> (Vec<String>, bool) {
    let mut skills = capability_refs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("skill"))
        .filter_map(|entry| entry.get("ref").and_then(Value::as_str))
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    skills.sort();
    skills.dedup();
    let truncated = skills.len() > MAX_CONTEXT_ITEMS as usize;
    skills.truncate(MAX_CONTEXT_ITEMS as usize);
    (skills, truncated)
}

async fn skill_feature(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    as_of: DateTime<Utc>,
) -> Result<ContextFeature, sqlx::Error> {
    let capability_refs: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT capability_refs FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut **tx)
            .await?;
    let (skills, skills_truncated) = task_required_skills(&capability_refs.0);
    let rows: Vec<(
        String,
        Option<String>,
        String,
        Option<String>,
        Option<DateTime<Utc>>,
        DateTime<Utc>,
    )> = if skills.is_empty() {
        Vec::new()
    } else {
        sqlx::query_as(
            r#"SELECT proposed_skill_slug,skill_snapshot_body_hash,source_outcome,re_run_outcome,verified_at,updated_at
               FROM trace_skill_promotions
               WHERE company_id=$1 AND status='promoted' AND lower(proposed_skill_slug)=ANY($2::text[])
                 AND created_at <= $3 AND updated_at <= $3
               ORDER BY updated_at DESC,id DESC LIMIT $4"#,
        )
        .bind(company_id)
        .bind(&skills)
        .bind(as_of)
        .bind(MAX_CONTEXT_ITEMS + 1)
        .fetch_all(&mut **tx)
        .await?
    };
    let (rows, rows_truncated) = bounded(rows);
    let truncated = skills_truncated || rows_truncated;
    let observed_at = rows.iter().map(|row| row.5).max();
    let items = rows
        .into_iter()
        .map(
            |(slug, body_hash, source_outcome, re_run_outcome, verified_at, updated_at)| {
                let (body_hash, body_hash_status) = match body_hash {
                    Some(hash)
                        if hash.len() == 64
                            && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                    {
                        (Some(hash.to_ascii_lowercase()), "sha256_shape_valid")
                    }
                    Some(_) => (None, "invalid_excluded"),
                    None => (None, "not_recorded"),
                };
                let source_outcome = match source_outcome.as_str() {
                    "success" | "error" | "timeout" | "cancelled" => source_outcome,
                    _ => "other".into(),
                };
                let re_run_outcome = re_run_outcome.map(|outcome| match outcome.as_str() {
                    "success" | "error" | "timeout" | "cancelled" => outcome,
                    _ => "other".into(),
                });
                json!({
                    "skill_slug":slug,"skill_body_hash":body_hash,"skill_body_hash_status":body_hash_status,
                    "source_outcome":source_outcome,"re_run_outcome":re_run_outcome,
                    "verified_at":verified_at,"updated_at":updated_at,
                    "promotion_status":"promoted",
                })
            },
        )
        .collect::<Vec<_>>();
    Ok(ContextFeature {
        kind: "learned_skill_evidence",
        source: "trace_skill_promotions",
        scope: json!({"company_id":company_id,"task_id":task_id,"required_skills":skills}),
        freshness: freshness(observed_at, as_of, Duration::days(90)),
        observed_at,
        expires_at: observed_at.map(|value| value + Duration::days(90)),
        confidence: None,
        confidence_status: "promotion_and_rerun_outcomes_only".into(),
        truncated,
        item_count: items.len(),
        items,
        exclusions: json!([
            "proposed_name",
            "proposed_description",
            "proposed_body",
            "proposed_memory_body",
            "verifier_notes",
            "error_taxonomy"
        ]),
    })
}

async fn coordination_feature(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    agent_ref: Option<&str>,
    as_of: DateTime<Utc>,
) -> Result<ContextFeature, sqlx::Error> {
    let row: (i64, i64, Option<DateTime<Utc>>) = sqlx::query_as(
        r#"SELECT count(*)::bigint,
                  count(*) FILTER (WHERE $3::text IS NOT NULL AND EXISTS(
                    SELECT 1 FROM agent_channel_acks ack
                    WHERE ack.company_id=message.company_id AND ack.message_id=message.id
                      AND lower(ack.principal)=lower($3) AND ack.receipt_id IS NOT NULL
                  ))::bigint,
                  max(message.created_at)
           FROM agent_channel_messages message
           WHERE message.company_id=$1 AND message.receipt_id IS NOT NULL AND message.created_at <= $4
             AND (message.task_id=$2 OR message.bead_id IN (
               SELECT bead_id FROM bead_task_correlations
               WHERE company_id=$1 AND task_id=$2 AND phase='linked'
             ))"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(agent_ref)
    .bind(as_of)
    .fetch_one(&mut **tx)
    .await?;
    let items = if row.0 == 0 {
        Vec::new()
    } else {
        vec![json!({
            "receipt_backed_messages":row.0,
            "acknowledged_by_agent":row.1,
            "unacknowledged_for_agent":if agent_ref.is_some() { Some(row.0-row.1) } else { None },
            "latest_message_at":row.2,
        })]
    };
    Ok(ContextFeature {
        kind: "coordination_handoffs",
        source: "agent_channel_messages+agent_channel_acks",
        scope: json!({"company_id":company_id,"task_id":task_id,"agent_ref":agent_ref}),
        freshness: freshness(row.2, as_of, Duration::days(7)),
        observed_at: row.2,
        expires_at: row.2.map(|value| value + Duration::days(7)),
        confidence: None,
        confidence_status: "receipt_backed_metadata_only".into(),
        truncated: false,
        item_count: items.len(),
        items,
        exclusions: json!([
            "message.body",
            "message.sender",
            "attachment_refs",
            "idempotency_key"
        ]),
    })
}

pub async fn build_selector_context(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    agent_ref: Option<&str>,
    as_of: DateTime<Utc>,
) -> Result<SelectorContextProjection, sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND id=$2 AND created_at <= $3)",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(as_of)
    .fetch_one(&mut **tx)
    .await?;
    if !exists {
        return Err(sqlx::Error::RowNotFound);
    }
    let agent = agent_ref.map(str::trim).filter(|value| !value.is_empty());
    if let Some(agent) = agent {
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND lower(name)=lower($2) AND status='active')",
        )
        .bind(company_id)
        .bind(agent)
        .fetch_one(&mut **tx)
        .await?;
        if !active {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    let features = vec![
        task_and_run_feature(tx, company_id, task_id, agent, as_of).await?,
        correlated_outcome_feature(tx, company_id, task_id, as_of).await?,
        memory_feature(tx, company_id, task_id, agent, as_of).await?,
        skill_feature(tx, company_id, task_id, as_of).await?,
        coordination_feature(tx, company_id, task_id, agent, as_of).await?,
    ];
    let digest_body = json!([
        "hsm.flywheel.selector_context.v1",
        company_id,
        task_id,
        agent,
        as_of,
        &features,
    ]);
    let context_digest = format!("{:x}", Sha256::digest(digest_body.to_string().as_bytes()));
    Ok(SelectorContextProjection {
        schema: "hsm.flywheel.selector_context.v1",
        company_id,
        task_id,
        agent_ref: agent.map(ToOwned::to_owned),
        as_of,
        context_digest,
        advisory_only: true,
        authoritative_for_admission: false,
        promotion_gate: "required_before_model_signal_use",
        features,
    })
}

async fn get_context(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ContextQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .map_err(|error| super::db_err("read selector context ledger clock", error))?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("begin selector context read", error))?;
    let projection = build_selector_context(
        &mut tx,
        company_id,
        query.task_id,
        query.agent_ref.as_deref(),
        as_of,
    )
    .await
    .map_err(|error| match error {
        sqlx::Error::RowNotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"task or active agent not found"})),
        ),
        other => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":other.to_string()})),
        ),
    })?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("commit selector context read", error))?;
    Ok(Json(
        serde_json::to_value(projection).unwrap_or_else(|_| json!({})),
    ))
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/flywheel/selector-context",
        get(get_context),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::agent_channel::{
        acknowledge, ensure_channel, send_message, ChannelSpec, EnvelopeScope,
    };
    use crate::company_os::bead_correlation::{link_bead_to_task, stamp_completion};

    fn feature<'a>(projection: &'a SelectorContextProjection, kind: &str) -> &'a ContextFeature {
        projection
            .features
            .iter()
            .find(|feature| feature.kind == kind)
            .expect("feature")
    }

    /// Each call runs on its own fresh transaction, preserving the
    /// separate-snapshot semantics the repeatability assertions rely on.
    async fn build_for_test(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        agent: Option<&str>,
        as_of: DateTime<Utc>,
    ) -> Result<SelectorContextProjection, sqlx::Error> {
        let mut tx = pool.begin().await?;
        let result = build_selector_context(&mut tx, company_id, task_id, agent, as_of).await;
        tx.commit().await?;
        result
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn context_is_bounded_redacted_tenant_scoped_and_repeatable(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-context','Flywheel Context') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let foreign_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-context-foreign','Foreign') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'worker-a','active') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs)
               VALUES($1,'Context task','open',1,'worker-a','[{"kind":"skill","ref":"learned-rust"}]') RETURNING id"#,
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let mut required_skills = vec![json!({"kind":"skill","ref":"learned-rust"})];
        required_skills
            .extend((0..24).map(|index| json!({"kind":"skill","ref":format!("skill-{index:02}")})));
        sqlx::query("UPDATE tasks SET capability_refs=$2 WHERE id=$1")
            .bind(task_id)
            .bind(sqlx::types::Json(json!(required_skills)))
            .execute(&pool)
            .await
            .unwrap();
        let foreign_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Foreign task','open',1) RETURNING id",
        ).bind(foreign_company).fetch_one(&pool).await.unwrap();

        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,external_system,summary,finished_at) VALUES($1,$2,$3,'success','test','RUN_SECRET',now()) RETURNING id",
        ).bind(company_id).bind(task_id).bind(agent_id).fetch_one(&pool).await.unwrap();
        let trace_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_run_traces(company_id,run_id,task_id,actor,prompt_hash,outcome,task_quality,context_snapshot) VALUES($1,$2,$3,'worker-a','PROMPT_SECRET','success',90,'{\"secret\":\"TRACE_SECRET\"}') RETURNING id",
        ).bind(company_id).bind(run_id).bind(task_id).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO agent_run_traces(company_id,task_id,actor,prompt_hash,outcome) VALUES($1,$2,'worker-a','FOREIGN_PROMPT_SECRET','success')",
        ).bind(foreign_company).bind(foreign_task).execute(&pool).await.unwrap();

        link_bead_to_task(
            &pool,
            company_id,
            "hsm-context-test",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        stamp_completion(&pool, company_id, "hsm-context-test", run_id, "owner")
            .await
            .unwrap();

        let mut memory_ids = Vec::new();
        for index in 0..25 {
            let memory_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_memory_entries(company_id,scope,company_agent_id,title,body,source,artifact_type,entity_type,entity_id,written_by,policy_version)
                   VALUES($1,'shared',$2,$3,$4,'SOURCE_SECRET','playbook','task',$5,'worker-a','policy-v1') RETURNING id"#,
            )
            .bind(company_id).bind(agent_id).bind(format!("memory-{index}"))
            .bind(format!("MEMORY_SECRET_{index}"))
            .bind(task_id.to_string()).fetch_one(&pool).await.unwrap();
            memory_ids.push(memory_id);
        }
        sqlx::query(
            r#"INSERT INTO company_memory_entries(company_id,scope,title,body,source,contains_pii,entity_type,entity_id)
               VALUES($1,'shared','pii','PII_SECRET','test',true,'task',$2)"#,
        ).bind(company_id).bind(task_id.to_string()).execute(&pool).await.unwrap();
        sqlx::query(
            r#"INSERT INTO company_memory_entries(company_id,scope,title,body,source,entity_type,entity_id)
               VALUES($1,'shared','foreign','FOREIGN_MEMORY_SECRET','test','task',$2)"#,
        ).bind(foreign_company).bind(foreign_task.to_string()).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type,confidence) VALUES($1,$2,$3,'supports',0.8)",
        ).bind(company_id).bind(memory_ids[23]).bind(memory_ids[24]).execute(&pool).await.unwrap();

        sqlx::query(
            r#"INSERT INTO trace_skill_promotions(
                   company_id,trace_id,proposed_skill_slug,status,skill_snapshot_body_hash,
                   source_outcome,re_run_task_id,re_run_trace_id,re_run_expected_run_id,
                   re_run_outcome,verified_at
               ) VALUES(
                   $1,$2,'learned-rust','promoted',$3,'success',$4,$2,$5,'success',now()
               )"#,
        )
        .bind(company_id)
        .bind(trace_id)
        .bind("b".repeat(64))
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::TaskThread {
                bead_id: "hsm-context-test".into(),
            },
            "worker-a",
        )
        .await
        .unwrap();
        let (message, _) = send_message(
            &pool,
            company_id,
            channel.id,
            "worker-a",
            "context-handoff",
            "MESSAGE_SECRET",
            json!([]),
            &EnvelopeScope {
                task_id: Some(task_id),
                bead_id: Some("hsm-context-test".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        acknowledge(&pool, company_id, message.id, "worker-a")
            .await
            .unwrap();

        let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&pool)
            .await
            .unwrap();
        let first = build_for_test(&pool, company_id, task_id, Some("worker-a"), as_of)
            .await
            .unwrap();
        let second = build_for_test(&pool, company_id, task_id, Some("worker-a"), as_of)
            .await
            .unwrap();
        assert_eq!(first, second, "fixed as_of projection must repeat exactly");
        assert_eq!(first.context_digest, second.context_digest);
        assert!(first.advisory_only);
        assert!(!first.authoritative_for_admission);
        assert_eq!(first.features.len(), 5);
        for projected in &first.features {
            assert!(!projected.source.is_empty());
            assert!(projected.scope.is_object());
            assert!(!projected.freshness.is_empty());
            assert!(!projected.confidence_status.is_empty());
        }
        let memory = feature(&first, "memory_provenance");
        assert!(memory.truncated);
        assert_eq!(memory.item_count, MAX_CONTEXT_ITEMS as usize);
        assert_eq!(memory.exclusions["sensitive_rows"], 1);
        assert!(memory.items.iter().any(|item| {
            item["confidence"]
                .as_f64()
                .is_some_and(|value| (value - 0.8).abs() < 0.000_01)
        }));
        assert_eq!(feature(&first, "learned_skill_evidence").item_count, 1);
        assert!(feature(&first, "learned_skill_evidence").truncated);
        assert_eq!(
            feature(&first, "coordination_handoffs").items[0]["receipt_backed_messages"],
            1
        );
        let serialized = serde_json::to_string(&first).unwrap();
        for secret in [
            "RUN_SECRET",
            "PROMPT_SECRET",
            "TRACE_SECRET",
            "MEMORY_SECRET_0",
            "PII_SECRET",
            "FOREIGN_MEMORY_SECRET",
            "FOREIGN_PROMPT_SECRET",
            "MESSAGE_SECRET",
            "SOURCE_SECRET",
        ] {
            assert!(!serialized.contains(secret), "secret leaked: {secret}");
        }
        assert!(matches!(
            build_for_test(&pool, foreign_company, task_id, Some("worker-a"), as_of).await,
            Err(sqlx::Error::RowNotFound)
        ));
        assert!(matches!(
            build_for_test(&pool, company_id, task_id, Some("missing-agent"), as_of).await,
            Err(sqlx::Error::RowNotFound)
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_context_is_labeled_and_cannot_change_selector_authority(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-context-stale','Stale Context') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Stale task','open',1) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        sqlx::query(
            r#"INSERT INTO company_memory_entries(company_id,scope,title,body,source,entity_type,entity_id,created_at,updated_at)
               VALUES($1,'shared','old','OLD_SECRET','test','task',$2,now()-interval '60 days',now()-interval '60 days')"#,
        ).bind(company_id).bind(task_id.to_string()).execute(&pool).await.unwrap();
        let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&pool)
            .await
            .unwrap();
        let projection = build_for_test(&pool, company_id, task_id, None, as_of)
            .await
            .unwrap();
        let memory = feature(&projection, "memory_provenance");
        // The only memory row is stale, so the feature-level label must be
        // "stale", not "mixed" (which would wrongly imply some current
        // content is also present).
        assert_eq!(memory.freshness, "stale");
        assert_eq!(memory.items[0]["freshness"], "stale");
        assert!(projection.advisory_only);
        assert!(!projection.authoritative_for_admission);
        assert!(!serde_json::to_string(&projection)
            .unwrap()
            .contains("OLD_SECRET"));
    }
}
