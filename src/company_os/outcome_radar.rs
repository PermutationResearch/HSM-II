//! Outcome Radar: ranked, evidence-backed next moves derived from durable company state.
//!
//! The radar is deliberately a read model. It may recommend work, but it does
//! not authorize execution or perform external side effects. Acceptance is
//! recorded as an operator decision and the resulting work must still enter
//! through the canonical task/admission path.

use std::collections::HashSet;

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(test)]
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

const RADAR_SCHEMA: &str = "company_os.outcome_radar.v1";
const MAX_LIMIT: i64 = 60;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct RankingFactors {
    pub impact: f64,
    pub urgency: f64,
    pub confidence: f64,
    pub effort: f64,
    pub risk: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Opportunity {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub source: String,
    pub evidence_refs: Vec<String>,
    pub owner_persona: Option<String>,
    pub priority: i32,
    pub next_action: String,
    pub requires_human: bool,
    pub ranking_factors: RankingFactors,
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RadarDecision {
    Accept,
    Dismiss,
}

#[derive(Debug, Deserialize)]
struct LimitQuery {
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    12
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionBody {
    decision: RadarDecision,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, FromRow)]
struct SignalSourceRow {
    id: Uuid,
    kind: String,
    source: String,
    description: String,
    severity: f32,
    created_at: String,
}

#[derive(Debug, FromRow)]
struct AnalyticsSourceRow {
    id: Uuid,
    signal_kind: String,
    entity_kind: String,
    metric_key: String,
    value: Option<f64>,
    confidence: f64,
    created_at: String,
}

#[derive(Debug, FromRow)]
struct QualitySourceRow {
    id: Uuid,
    entity_kind: String,
    check_key: String,
    title: String,
    severity: String,
    status: String,
    updated_at: String,
}

#[derive(Debug, FromRow)]
struct GoalSourceRow {
    id: Uuid,
    title: String,
    description: Option<String>,
    updated_at: String,
}

fn clamp_unit(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Rank without hiding the decision behind an unexplained scalar. The score is
/// an ordering implementation detail; the API exposes the five factors so an
/// operator can see why a move is ahead of another one.
fn rank_score(factors: &RankingFactors) -> f64 {
    (factors.impact * 0.40) + (factors.urgency * 0.25) + (factors.confidence * 0.20)
        - (factors.effort * 0.10)
        - (factors.risk * 0.05)
}

pub(crate) fn rank_opportunities(
    mut opportunities: Vec<Opportunity>,
    limit: usize,
) -> Vec<Opportunity> {
    opportunities.sort_by(|left, right| {
        rank_score(&right.ranking_factors)
            .total_cmp(&rank_score(&left.ranking_factors))
            .then_with(|| right.priority.cmp(&left.priority))
            .then_with(|| left.id.cmp(&right.id))
    });
    opportunities.truncate(limit);
    opportunities
}

#[cfg(test)]
fn radar_schema() -> &'static str {
    RADAR_SCHEMA
}

fn factors(impact: f64, urgency: f64, confidence: f64, effort: f64, risk: f64) -> RankingFactors {
    RankingFactors {
        impact: clamp_unit(impact),
        urgency: clamp_unit(urgency),
        confidence: clamp_unit(confidence),
        effort: clamp_unit(effort),
        risk: clamp_unit(risk),
    }
}

fn humanize(value: &str) -> String {
    value
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn shorten(value: &str, max: usize) -> String {
    let value = value.trim();
    if value.chars().count() <= max {
        return value.to_string();
    }
    let prefix = value
        .chars()
        .take(max.saturating_sub(1))
        .collect::<String>();
    format!("{prefix}…")
}

fn signal_opportunity(row: SignalSourceRow) -> Opportunity {
    let severity = clamp_unit(f64::from(row.severity));
    let kind = humanize(&row.kind);
    Opportunity {
        id: format!("signal:{}", row.id),
        kind: "intelligence_signal".into(),
        title: format!("Investigate {kind}: {}", shorten(&row.description, 84)),
        summary: row.description,
        source: row.source,
        evidence_refs: vec![format!("intelligence_signal:{}", row.id)],
        owner_persona: Some("operator".into()),
        priority: (severity * 100.0).round() as i32,
        next_action: "Review the signal and create a scoped response".into(),
        requires_human: true,
        ranking_factors: factors(severity, severity, 0.8, 0.35, 0.25),
        created_at: row.created_at,
    }
}

fn analytics_opportunity(row: AnalyticsSourceRow) -> Opportunity {
    let impact: f64 = match row.signal_kind.as_str() {
        "anomaly" => 0.82,
        "optimization" => 0.68,
        _ => 0.62,
    };
    let urgency = if row.signal_kind == "anomaly" {
        0.78
    } else {
        0.48
    };
    let metric = format!(
        "{} · {}",
        humanize(&row.entity_kind),
        humanize(&row.metric_key)
    );
    let value = row
        .value
        .map(|number| format!(" ({number:.2})"))
        .unwrap_or_default();
    Opportunity {
        id: format!("analytics:{}", row.id),
        kind: "business_signal".into(),
        title: format!("{} {metric}{value}", humanize(&row.signal_kind)),
        summary: format!("A {} signal was recorded for {metric}.", row.signal_kind),
        source: "company_analytics_signals".into(),
        evidence_refs: vec![format!("company_analytics_signal:{}", row.id)],
        owner_persona: Some("operator".into()),
        priority: (impact * 100.0).round() as i32,
        next_action: "Inspect the underlying business evidence and decide whether to act".into(),
        requires_human: true,
        ranking_factors: factors(impact, urgency, row.confidence, 0.45, 0.30),
        created_at: row.created_at,
    }
}

fn quality_opportunity(row: QualitySourceRow) -> Opportunity {
    let (impact, urgency) = match row.status.as_str() {
        "fail" => (0.9, 0.9),
        "warn" => (0.66, 0.65),
        _ => (0.45, 0.35),
    };
    let severity: f64 = match row.severity.as_str() {
        "critical" => 1.0,
        "high" => 0.85,
        "medium" => 0.62,
        _ => 0.35,
    };
    Opportunity {
        id: format!("quality:{}", row.id),
        kind: "data_quality".into(),
        title: format!("Repair data quality: {}", row.title),
        summary: format!(
            "{} is {} for {}.",
            row.check_key, row.status, row.entity_kind
        ),
        source: "company_data_quality_checks".into(),
        evidence_refs: vec![format!("data_quality_check:{}", row.id)],
        owner_persona: Some("operator".into()),
        priority: (severity * 100.0).round() as i32,
        next_action: "Review the failed check and assign corrective work".into(),
        requires_human: true,
        ranking_factors: factors(impact, urgency, severity, 0.42, 0.22),
        created_at: row.updated_at,
    }
}

fn goal_opportunity(row: GoalSourceRow) -> Opportunity {
    let description = row
        .description
        .unwrap_or_else(|| "No active task is linked to this goal yet.".into());
    Opportunity {
        id: format!("goal:{}", row.id),
        kind: "unlinked_goal".into(),
        title: format!("Move goal forward: {}", row.title),
        summary: description,
        source: "goals".into(),
        evidence_refs: vec![format!("goal:{}", row.id)],
        owner_persona: Some("operator".into()),
        priority: 58,
        next_action: "Create the first task that advances this goal".into(),
        requires_human: true,
        ranking_factors: factors(0.72, 0.42, 0.7, 0.38, 0.18),
        created_at: row.updated_at,
    }
}

async fn decision_subjects(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<HashSet<String>, sqlx::Error> {
    let rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT subject_id FROM governance_events
           WHERE company_id = $1
             AND action = 'outcome_radar_decision'
             AND subject_type = 'outcome_radar'
             AND payload ->> 'decision' IN ('accept', 'dismiss')"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

async fn opportunity_for_update_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    prefix: &str,
    source_id: Uuid,
) -> Result<Option<Opportunity>, sqlx::Error> {
    match prefix {
        "signal" => sqlx::query_as::<_, SignalSourceRow>(
            r#"SELECT id, kind, source, description, severity, created_at::text
               FROM intelligence_signals
               WHERE id=$1 AND company_id=$2 AND composed_task_id IS NULL
               FOR UPDATE"#,
        )
        .bind(source_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
        .await
        .map(|row| row.map(signal_opportunity)),
        "analytics" => sqlx::query_as::<_, AnalyticsSourceRow>(
            r#"SELECT id, signal_kind, entity_kind, metric_key, value, confidence, created_at::text
               FROM company_analytics_signals
               WHERE id=$1 AND company_id=$2
                 AND created_at >= now() - interval '30 days'
               FOR UPDATE"#,
        )
        .bind(source_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
        .await
        .map(|row| row.map(analytics_opportunity)),
        "quality" => sqlx::query_as::<_, QualitySourceRow>(
            r#"SELECT id, entity_kind, check_key, title, severity, status, updated_at::text
               FROM company_data_quality_checks
               WHERE id=$1 AND company_id=$2 AND status IN ('warn','fail')
               FOR UPDATE"#,
        )
        .bind(source_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
        .await
        .map(|row| row.map(quality_opportunity)),
        "goal" => sqlx::query_as::<_, GoalSourceRow>(
            r#"SELECT g.id, g.title, g.description, g.updated_at::text
               FROM goals g
               WHERE g.id=$1 AND g.company_id=$2
                 AND g.status NOT IN ('done','cancelled','closed')
                 AND g.created_at < now() - interval '2 hours'
                 AND NOT EXISTS (
                   SELECT 1 FROM tasks t
                   WHERE t.company_id=$2
                     AND t.state NOT IN ('done','closed','cancelled')
                     AND (t.primary_goal_id=g.id OR g.id::text = ANY(SELECT jsonb_array_elements_text(t.goal_ancestry)))
                 )
               FOR UPDATE OF g"#,
        )
        .bind(source_id)
        .bind(company_id)
        .fetch_optional(&mut **tx)
        .await
        .map(|row| row.map(goal_opportunity)),
        _ => Ok(None),
    }
}

async fn get_radar(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<LimitQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let limit = query.limit.clamp(1, MAX_LIMIT) as usize;
    let decided = decision_subjects(pool, company_id).await.map_err(db_err)?;
    let mut opportunities = Vec::new();

    let signals = sqlx::query_as::<_, SignalSourceRow>(
        r#"SELECT id, kind, source, description, severity, created_at::text
           FROM intelligence_signals
           WHERE company_id = $1 AND composed_task_id IS NULL
             AND created_at >= now() - interval '30 days'
           ORDER BY severity DESC, created_at DESC LIMIT 80"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    opportunities.extend(signals.into_iter().map(signal_opportunity));

    let analytics = sqlx::query_as::<_, AnalyticsSourceRow>(
        r#"SELECT id, signal_kind, entity_kind, metric_key, value, confidence, created_at::text
           FROM company_analytics_signals
           WHERE company_id = $1 AND created_at >= now() - interval '30 days'
           ORDER BY confidence DESC, created_at DESC LIMIT 80"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    opportunities.extend(analytics.into_iter().map(analytics_opportunity));

    let quality = sqlx::query_as::<_, QualitySourceRow>(
        r#"SELECT id, entity_kind, check_key, title, severity, status, updated_at::text
           FROM company_data_quality_checks
           WHERE company_id = $1 AND status IN ('warn', 'fail')
           ORDER BY CASE status WHEN 'fail' THEN 0 ELSE 1 END, updated_at DESC LIMIT 80"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    opportunities.extend(quality.into_iter().map(quality_opportunity));

    let goals = sqlx::query_as::<_, GoalSourceRow>(
        r#"SELECT g.id, g.title, g.description, g.updated_at::text
           FROM goals g
           WHERE g.company_id = $1
             AND g.status NOT IN ('done', 'cancelled', 'closed')
             AND g.created_at < now() - interval '2 hours'
             AND NOT EXISTS (
               SELECT 1 FROM tasks t
               WHERE t.company_id = $1
                 AND t.state NOT IN ('done', 'closed', 'cancelled')
                 AND (t.primary_goal_id = g.id OR g.id::text = ANY(SELECT jsonb_array_elements_text(t.goal_ancestry)))
             )
           ORDER BY g.updated_at DESC LIMIT 40"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    opportunities.extend(goals.into_iter().map(goal_opportunity));

    opportunities.retain(|opportunity| !decided.contains(&opportunity.id));
    let ranked = rank_opportunities(opportunities, limit);
    Ok(Json(json!({
        "schema": RADAR_SCHEMA,
        "company_id": company_id,
        "opportunities": ranked,
        "summary": {
            "count": ranked.len(),
            "proposal_only": true,
            "source_families": ["intelligence_signals", "company_analytics_signals", "company_data_quality_checks", "goals"],
        },
        "generated_at": chrono::Utc::now().to_rfc3339(),
    })))
}

async fn decide_radar(
    State(st): State<ConsoleState>,
    Path((company_id, opportunity_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let Some((prefix, source_id)) = opportunity_id.split_once(':') else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid outcome radar opportunity id" })),
        ));
    };
    let Ok(source_id) = Uuid::parse_str(source_id) else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid outcome radar opportunity id" })),
        ));
    };
    if !matches!(prefix, "signal" | "analytics" | "quality" | "goal") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid outcome radar opportunity id" })),
        ));
    }
    let note = super::work_package_governance::redact_text(body.note.unwrap_or_default().trim());
    if note.chars().count() > 1000 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "note is too long" })),
        ));
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("outcome-radar:{company_id}:{opportunity_id}"))
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;

    let existing: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        r#"SELECT id, payload ->> 'decision', payload ->> 'task_id'
           FROM governance_events
           WHERE company_id = $1 AND action = 'outcome_radar_decision'
             AND subject_type = 'outcome_radar' AND subject_id = $2
           ORDER BY created_at DESC, id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&opportunity_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let requested_decision = match body.decision {
        RadarDecision::Accept => "accept",
        RadarDecision::Dismiss => "dismiss",
    };
    if let Some((receipt_id, recorded_decision, recorded_task_id)) = existing {
        if recorded_decision != requested_decision {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({ "error": "outcome radar opportunity already has a different decision" }),
                ),
            ));
        }
        tx.commit().await.map_err(db_err)?;
        return Ok(Json(json!({
            "schema": RADAR_SCHEMA,
            "opportunity_id": opportunity_id,
            "decision": requested_decision,
            "decision_receipt_id": receipt_id,
            "task_id": recorded_task_id,
            "idempotent": true,
        })));
    }

    let Some(opportunity) = opportunity_for_update_tx(&mut tx, company_id, prefix, source_id)
        .await
        .map_err(db_err)?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "outcome radar opportunity not found" })),
        ));
    };

    let task_id = if matches!(body.decision, RadarDecision::Accept) {
        let specification = format!(
            "{}\n\nOutcome Radar recommendation:\n{}",
            opportunity.summary, opportunity.next_action
        );
        let source_ref = format!("outcome-radar:{opportunity_id}");
        let created = super::http_tasks::create_task_tx(
            &mut tx,
            company_id,
            &actor,
            &governance,
            super::http_tasks::CreateTaskBody {
                title: opportunity.title.clone(),
                specification: Some(specification),
                capability_refs: Some(vec![json!({
                    "kind": "ticket",
                    "ref": &opportunity.id,
                    "role": "source_opportunity",
                })]),
                source: Some("api".into()),
                source_ref: Some(source_ref.clone()),
                intent: Some("outcome_radar.accept".into()),
                evidence_refs: Some(opportunity.evidence_refs.clone()),
                dedupe_keys: Some(vec![source_ref]),
                tags: Some(vec!["outcome-radar".into()]),
                primary_goal_id: (prefix == "goal").then_some(source_id),
                owner_persona: opportunity.owner_persona.clone(),
                priority: Some(opportunity.priority),
                ..Default::default()
            },
        )
        .await?;
        let created_task_id = created.task.id;

        if prefix == "signal" {
            let updated = sqlx::query(
                r#"UPDATE intelligence_signals
                   SET composed_task_id=$1, processed_at=now()
                   WHERE id=$2 AND company_id=$3 AND composed_task_id IS NULL"#,
            )
            .bind(created_task_id)
            .bind(source_id)
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            if updated.rows_affected() != 1 {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "outcome radar signal was claimed concurrently" })),
                ));
            }
        }

        Some(created_task_id)
    } else {
        None
    };

    let decision_receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "outcome_radar_decision",
        "outcome_radar",
        &opportunity_id,
        super::work_package_governance::redact_value(&json!({
            "schema": "company_os.outcome_radar_decision.v1",
            "decision": requested_decision,
            "task_id": task_id,
            "note": note,
            "opportunity": opportunity,
        })),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({
        "schema": RADAR_SCHEMA,
        "opportunity_id": opportunity_id,
        "decision": requested_decision,
        "decision_receipt_id": decision_receipt_id,
        "task_id": task_id,
        "idempotent": false,
    })))
}

fn db_err(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error.to_string() })),
    )
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/intelligence/outcome-radar",
            get(get_radar),
        )
        .route(
            "/api/company/companies/:company_id/intelligence/outcome-radar/:opportunity_id/decision",
            post(decide_radar),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn seed_read_principal(pool: &PgPool, company_id: Uuid, name: &str) -> String {
        let principal_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_agents(company_id,name,role,status)
               VALUES($1,$2,'owner','active') RETURNING id"#,
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw = format!("hsmp_radar_read_{name}_{company_id}");
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(
                   company_id,principal,token_hash,created_by,principal_kind,principal_id
               ) VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(
            &raw,
        ))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        raw
    }

    async fn seed_task_principal(
        pool: &PgPool,
        company_id: Uuid,
        name: &str,
    ) -> (String, super::super::http_api::VerifiedMutationAdmission) {
        let raw = seed_read_principal(pool, company_id, name).await;
        let principal_id: Uuid =
            sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name=$2")
                .bind(company_id)
                .bind(name)
                .fetch_one(pool)
                .await
                .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_agents(company_id,name,role,status)
               VALUES($1,'radar-delegation-root','owner','active')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations(
                   company_id,grantor,grantee,action_scope,expires_at,
                   grantor_kind,grantor_id,grantee_kind,grantee_id
               ) VALUES(
                   $1,'radar-delegation-root',$2,$3,now()+interval '1 hour',
                   'company_agent',$4,'company_agent',$5
               )"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        (
            raw,
            super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: name.to_string(),
                platform_authority: false,
            },
        )
    }

    fn opportunity(id: &str, factors: RankingFactors) -> Opportunity {
        Opportunity {
            id: id.into(),
            kind: "test".into(),
            title: id.into(),
            summary: String::new(),
            source: "test".into(),
            evidence_refs: vec![id.into()],
            owner_persona: None,
            priority: 0,
            next_action: "Review".into(),
            requires_human: true,
            ranking_factors: factors,
            created_at: "2026-08-31T00:00:00Z".into(),
        }
    }

    #[test]
    fn ranks_high_impact_low_effort_moves_first() {
        let ranked = rank_opportunities(
            vec![
                opportunity("slow", factors(0.95, 0.8, 0.9, 0.9, 0.8)),
                opportunity("move", factors(0.8, 0.8, 0.9, 0.1, 0.1)),
            ],
            10,
        );
        assert_eq!(
            ranked
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["move", "slow"]
        );
    }

    #[test]
    fn ranking_is_deterministic_and_limit_is_bounded() {
        let ranked = rank_opportunities(
            vec![
                opportunity("b", factors(0.5, 0.5, 0.5, 0.5, 0.5)),
                opportunity("a", factors(0.5, 0.5, 0.5, 0.5, 0.5)),
                opportunity("c", factors(0.5, 0.5, 0.5, 0.5, 0.5)),
            ],
            2,
        );
        assert_eq!(
            ranked
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
    }

    #[test]
    fn ranking_factors_are_unit_bounded_at_the_boundary() {
        assert_eq!(clamp_unit(-1.0), 0.0);
        assert_eq!(clamp_unit(0.4), 0.4);
        assert_eq!(clamp_unit(2.0), 1.0);
        assert_eq!(clamp_unit(f64::NAN), 0.0);
    }

    #[test]
    fn schema_is_versioned() {
        assert_eq!(radar_schema(), "company_os.outcome_radar.v1");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn radar_read_requires_a_company_bound_principal(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('radar-read-auth','Radar Read Auth') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('radar-read-foreign','Radar Read Foreign') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let valid_token = seed_read_principal(&pool, company_id, "radar-reader").await;
        let foreign_token =
            seed_read_principal(&pool, other_company_id, "foreign-radar-reader").await;
        let app = router().with_state(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-radar-read-auth"),
            Some(pool),
        ));
        let uri = format!("/api/company/companies/{company_id}/intelligence/outcome-radar");

        let missing = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

        let foreign = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        foreign_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(foreign.status(), StatusCode::UNAUTHORIZED);

        let valid = app
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        valid_token,
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(valid.status(), StatusCode::OK);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn radar_accept_creates_one_task_and_authenticated_receipts(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('radar-atomic','Radar Atomic') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let signal_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO intelligence_signals(company_id,kind,source,description,severity)
               VALUES($1,'custom','unit-test','Investigate the atomic Radar path',0.9)
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let (principal_token, admission) =
            seed_task_principal(&pool, company_id, "radar-acceptor").await;
        let app = router().with_state(ConsoleState::new(
            "/tmp/radar-atomic".into(),
            Some(pool.clone()),
        ));
        let uri = format!(
            "/api/company/companies/{company_id}/intelligence/outcome-radar/signal:{signal_id}/decision"
        );
        let request = || {
            let mut request = Request::builder()
                .method("POST")
                .uri(&uri)
                .header("content-type", "application/json")
                .header(
                    super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    &principal_token,
                )
                .body(Body::from(r#"{"decision":"accept"}"#))
                .unwrap();
            request.extensions_mut().insert(admission.clone());
            request
        };

        let first = app.clone().oneshot(request()).await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let first_body = axum::body::to_bytes(first.into_body(), 64 * 1024)
            .await
            .unwrap();
        let first_json: Value = serde_json::from_slice(&first_body).unwrap();
        let task_id = Uuid::parse_str(first_json["task_id"].as_str().unwrap()).unwrap();
        assert_eq!(first_json["idempotent"], false);

        let retry = app.oneshot(request()).await.unwrap();
        assert_eq!(retry.status(), StatusCode::OK);
        let retry_body = axum::body::to_bytes(retry.into_body(), 64 * 1024)
            .await
            .unwrap();
        let retry_json: Value = serde_json::from_slice(&retry_body).unwrap();
        assert_eq!(retry_json["task_id"], json!(task_id));
        assert_eq!(retry_json["idempotent"], true);

        let task_count: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let composed_task_id: Option<Uuid> =
            sqlx::query_scalar("SELECT composed_task_id FROM intelligence_signals WHERE id=$1")
                .bind(signal_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let (SqlxJson(capability_refs),): (SqlxJson<Value>,) =
            sqlx::query_as("SELECT capability_refs FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let created_event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='created'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipts: Vec<(String, String)> = sqlx::query_as(
            r#"SELECT action,actor FROM governance_events
               WHERE company_id=$1 AND action IN ('task_created','outcome_radar_decision')
               ORDER BY action"#,
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();

        assert_eq!(task_count, 1);
        assert_eq!(composed_task_id, Some(task_id));
        assert_eq!(created_event_count, 1);
        assert!(capability_refs.as_array().unwrap().iter().any(|reference| {
            reference["kind"] == "label" && reference["ref"] == "intent:outcome-radar-accept"
        }));
        assert!(capability_refs.as_array().unwrap().iter().any(|reference| {
            reference["kind"] == "ticket" && reference["role"] == "flat_bead"
        }));
        assert_eq!(
            receipts,
            vec![
                ("outcome_radar_decision".into(), "radar-acceptor".into()),
                ("task_created".into(), "radar-acceptor".into()),
            ]
        );
    }
}
