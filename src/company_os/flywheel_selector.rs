//! Deterministic, explainable task recommendations for the Agent Flywheel.
//!
//! A recommendation is deliberately not a claim, checkout, dispatch, or
//! authorization decision. The canonical task-admission boundary remains the
//! only execution authority.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool};
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{
    governance_context_tx, resolve_principal_tx, with_governance, SCOPE_TASKS,
};
use super::{db_err, no_db, verify_company};

pub const SELECTOR_VERSION: &str = "hsm.flywheel.selector.v1";
const MAX_RECOMMENDATIONS: i64 = 50;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;
const MAX_BEAD_EVIDENCE_BYTES: usize = 32 * 1024;

#[derive(Debug, Deserialize)]
struct RecommendationQuery {
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
}

#[derive(Debug, Deserialize)]
struct RecordSelectionBody {
    task_id: Uuid,
    idempotency_key: String,
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RecordBeadEvidenceBody {
    bead_id: String,
    task_id: Uuid,
    captured_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    gate_summary: Value,
    capacity_summary: Value,
    source_revision: String,
}

#[derive(Debug, Deserialize)]
struct PrepareClaimBody {
    idempotency_key: String,
    #[serde(default)]
    bead_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DirectClaimOfferBody {
    task_id: Uuid,
    bead_id: String,
    idempotency_key: String,
    #[serde(default)]
    selection_decision_id: Option<Uuid>,
}

#[derive(Debug, FromRow, Serialize)]
struct BeadEvidenceRow {
    id: Uuid,
    company_id: Uuid,
    bead_id: String,
    task_id: Uuid,
    snapshot_digest: String,
    captured_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    gate_summary: SqlxJson<Value>,
    capacity_summary: SqlxJson<Value>,
    source_revision: String,
    recorded_by: String,
    receipt_id: Uuid,
    created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ExistingDecision {
    id: Uuid,
    receipt_id: Uuid,
    task_id: Uuid,
    agent_ref: Option<String>,
    company_agent_id: Option<Uuid>,
    requested_agent_ref: Option<String>,
    created_by: String,
    recommendation: SqlxJson<Value>,
}

fn default_limit() -> i64 {
    20
}

#[derive(Debug, FromRow)]
struct CandidateRow {
    id: Uuid,
    title: String,
    owner_persona: Option<String>,
    owner_capabilities: Option<String>,
    owner_adapter_config: Option<SqlxJson<Value>>,
    priority: i32,
    due_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    capability_refs: SqlxJson<Value>,
    downstream_dependents: i64,
    failed_attempts: i64,
    active_runs_for_owner: i64,
    active_company_runs: i64,
    autonomy_allowed: Option<bool>,
    max_concurrent_runs: Option<i64>,
    daily_budget_cents: Option<i64>,
    daily_spend_cents: i64,
    agent_budget_cents: Option<i64>,
    agent_spend_cents: i64,
    unresolved_agent_spend_events: i64,
    bead_id: Option<String>,
    bead_snapshot_digest: Option<String>,
    bead_captured_at: Option<DateTime<Utc>>,
    bead_expires_at: Option<DateTime<Utc>>,
    bead_gate_summary: Option<SqlxJson<Value>>,
    bead_capacity_summary: Option<SqlxJson<Value>>,
    bead_source_revision: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ScoreComponent {
    pub name: &'static str,
    pub value: i64,
    pub contribution: i64,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FlywheelRecommendation {
    pub task_id: Uuid,
    pub title: String,
    pub agent_ref: Option<String>,
    pub score: i64,
    pub score_components: Vec<ScoreComponent>,
    pub required_skills: Vec<String>,
    pub matched_skills: Vec<String>,
    pub capability_fit: String,
    pub bead_evidence: BeadEvidenceProjection,
    pub advisory_context_digest: Option<String>,
    pub advisory_context: Option<Value>,
    pub selector_version: &'static str,
    pub evaluated_at: DateTime<Utc>,
    pub advisory_only: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct BeadEvidenceProjection {
    pub status: String,
    pub bead_id: Option<String>,
    pub snapshot_digest: Option<String>,
    pub captured_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub source_revision: Option<String>,
    pub gate_summary: Option<Value>,
    pub capacity_summary: Option<Value>,
}

fn normalized_skill_set(values: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    values
        .into_iter()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}

fn required_skills(capability_refs: &Value) -> Vec<String> {
    let Some(refs) = capability_refs.as_array() else {
        return vec![];
    };
    let mut out = BTreeSet::new();
    for reference in refs {
        if reference.get("kind").and_then(Value::as_str) != Some("skill") {
            continue;
        }
        if let Some(value) = reference.get("ref").and_then(Value::as_str) {
            let value = value.trim().to_ascii_lowercase();
            if !value.is_empty() {
                out.insert(value);
            }
        }
    }
    out.into_iter().collect()
}

fn agent_skills(capabilities: Option<&str>, adapter_config: &Value) -> BTreeSet<String> {
    let csv = capabilities
        .unwrap_or_default()
        .split(',')
        .map(ToOwned::to_owned);
    let configured = adapter_config
        .pointer("/paperclip/skills")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned);
    normalized_skill_set(csv.chain(configured))
}

fn score_candidate(
    candidate: &CandidateRow,
    agent_ref: Option<&str>,
    candidate_agent_skills: Option<&BTreeSet<String>>,
    evaluated_at: DateTime<Utc>,
) -> Option<FlywheelRecommendation> {
    let required = required_skills(&candidate.capability_refs.0);
    let required_set = normalized_skill_set(required.clone());
    let matched: Vec<String> = candidate_agent_skills
        .map(|skills| required_set.intersection(skills).cloned().collect())
        .unwrap_or_default();
    let capability_fit = if required_set.is_empty() {
        "not_required".to_string()
    } else if candidate_agent_skills.is_none() {
        "not_evaluated".to_string()
    } else if matched.len() == required_set.len() {
        "exact".to_string()
    } else {
        "missing_required_skill".to_string()
    };
    // A supplied agent turns skill fit into a hard recommendation filter. The
    // operator can choose another agent or add a capability; scoring never
    // silently routes a task to a mismatched worker.
    if agent_ref.is_some() && capability_fit == "missing_required_skill" {
        return None;
    }

    // Capacity and hard monetary limits are constraints, never soft score
    // bonuses. Missing policy is represented explicitly and excluded from the
    // score; a configured exhausted limit removes the task from the ready
    // recommendation set.
    if candidate.autonomy_allowed == Some(false) {
        return None;
    }
    let capacity_status = match candidate.max_concurrent_runs {
        Some(limit) if candidate.active_company_runs >= limit => return None,
        Some(_) => "available",
        None => "not_configured",
    };
    let daily_budget_status = match candidate.daily_budget_cents {
        Some(limit) if candidate.daily_spend_cents >= limit => return None,
        Some(_) => "available",
        None => "not_configured",
    };
    if candidate.agent_budget_cents.is_some() && candidate.unresolved_agent_spend_events > 0 {
        return None;
    }
    let agent_budget_status = match candidate.agent_budget_cents {
        Some(limit) if candidate.agent_spend_cents >= limit => return None,
        Some(_) => "available",
        None => "not_configured",
    };

    let now = evaluated_at;
    let bead_evidence = BeadEvidenceProjection {
        status: match (
            candidate.bead_id.as_ref(),
            candidate.bead_snapshot_digest.as_ref(),
            candidate.bead_expires_at,
        ) {
            (None, _, _) => "not_linked",
            (Some(_), None, _) => "missing",
            (Some(_), Some(_), Some(expires_at)) if expires_at <= now => "stale",
            (Some(_), Some(_), Some(_)) => "current",
            _ => "invalid",
        }
        .into(),
        bead_id: candidate.bead_id.clone(),
        snapshot_digest: candidate.bead_snapshot_digest.clone(),
        captured_at: candidate.bead_captured_at,
        expires_at: candidate.bead_expires_at,
        source_revision: candidate.bead_source_revision.clone(),
        gate_summary: candidate
            .bead_gate_summary
            .as_ref()
            .map(|value| value.0.clone()),
        capacity_summary: candidate
            .bead_capacity_summary
            .as_ref()
            .map(|value| value.0.clone()),
    };
    let age_hours = now
        .signed_duration_since(candidate.created_at)
        .num_hours()
        .clamp(0, 24 * 14);
    let urgency = match candidate.due_at {
        Some(due) if due <= now => 40,
        Some(due) if due <= now + chrono::Duration::hours(24) => 25,
        Some(due) if due <= now + chrono::Duration::days(7) => 10,
        _ => 0,
    };
    let priority = i64::from(candidate.priority).clamp(-1000, 1000) * 10;
    let unblock = candidate.downstream_dependents.clamp(0, 20) * 8;
    let age = (age_hours / 24).clamp(0, 14);
    let retry_penalty = candidate.failed_attempts.clamp(0, 10) * -15;
    let load_penalty = candidate.active_runs_for_owner.clamp(0, 10) * -10;
    let fit_bonus = if capability_fit == "exact" { 30 } else { 0 };
    let components = vec![
        ScoreComponent {
            name: "priority",
            value: i64::from(candidate.priority),
            contribution: priority,
            detail: "task priority × 10".into(),
        },
        ScoreComponent {
            name: "urgency",
            value: urgency,
            contribution: urgency,
            detail: "overdue/near-due deadline tier".into(),
        },
        ScoreComponent {
            name: "downstream_unblock",
            value: candidate.downstream_dependents,
            contribution: unblock,
            detail: "direct blocked dependents × 8".into(),
        },
        ScoreComponent {
            name: "age",
            value: age_hours,
            contribution: age,
            detail: "one point per queued day, capped at 14".into(),
        },
        ScoreComponent {
            name: "failed_attempts",
            value: candidate.failed_attempts,
            contribution: retry_penalty,
            detail: "retry penalty; does not override admission".into(),
        },
        ScoreComponent {
            name: "agent_load",
            value: candidate.active_runs_for_owner,
            contribution: load_penalty,
            detail: "active runs for assigned/requested agent".into(),
        },
        ScoreComponent {
            name: "capability_fit",
            value: i64::from(capability_fit == "exact"),
            contribution: fit_bonus,
            detail: capability_fit.clone(),
        },
        ScoreComponent {
            name: "autonomy_policy",
            value: i64::from(candidate.autonomy_allowed.unwrap_or(false)),
            contribution: 0,
            detail: match candidate.autonomy_allowed {
                Some(true) => "configured_enabled".into(),
                Some(false) => "configured_disabled".into(),
                None => "not_configured".into(),
            },
        },
        ScoreComponent {
            name: "company_capacity",
            value: candidate.active_company_runs,
            contribution: 0,
            detail: format!(
                "status={capacity_status}; active={}; limit={}",
                candidate.active_company_runs,
                candidate
                    .max_concurrent_runs
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "unavailable".into())
            ),
        },
        ScoreComponent {
            name: "company_daily_budget_cents",
            value: candidate.daily_spend_cents,
            contribution: 0,
            detail: format!(
                "status={daily_budget_status}; used={}; limit={}",
                candidate.daily_spend_cents,
                candidate
                    .daily_budget_cents
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "unavailable".into())
            ),
        },
        ScoreComponent {
            name: "agent_monthly_budget_cents",
            value: candidate.agent_spend_cents,
            contribution: 0,
            detail: format!(
                "status={agent_budget_status}; used={}; limit={}",
                candidate.agent_spend_cents,
                candidate
                    .agent_budget_cents
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "unavailable".into())
            ),
        },
    ];
    let score = components
        .iter()
        .map(|component| component.contribution)
        .sum();
    Some(FlywheelRecommendation {
        task_id: candidate.id,
        title: candidate.title.clone(),
        agent_ref: agent_ref
            .map(ToOwned::to_owned)
            .or_else(|| candidate.owner_persona.clone()),
        score,
        score_components: components,
        required_skills: required,
        matched_skills: matched,
        capability_fit,
        bead_evidence,
        advisory_context_digest: None,
        advisory_context: None,
        selector_version: SELECTOR_VERSION,
        evaluated_at,
        advisory_only: true,
    })
}

struct ResolvedActiveAgent {
    id: Uuid,
    name: String,
    skills: BTreeSet<String>,
}

async fn resolve_active_agent(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<Option<ResolvedActiveAgent>, sqlx::Error> {
    let Some(identity) =
        super::spend_identity::resolve_active_spend_agent(pool, company_id, agent_ref).await?
    else {
        return Ok(None);
    };
    let row: Option<(String, Option<String>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT name,capabilities,adapter_config FROM company_agents
           WHERE company_id=$1 AND id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(identity.id)
    .fetch_optional(pool)
    .await?;
    let Some((name, capabilities, adapter_config)) = row else {
        return Ok(None);
    };
    Ok(Some(ResolvedActiveAgent {
        id: identity.id,
        name,
        skills: agent_skills(capabilities.as_deref(), &adapter_config.0),
    }))
}

pub(crate) async fn rank_ready_tasks(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: Option<&str>,
    limit: i64,
) -> Result<Vec<FlywheelRecommendation>, sqlx::Error> {
    let resolved_agent = match agent_ref.map(str::trim).filter(|value| !value.is_empty()) {
        Some(agent) => match resolve_active_agent(pool, company_id, agent).await? {
            Some(agent) => Some(agent),
            None => return Ok(Vec::new()),
        },
        None => None,
    };
    let canonical_agent_ref = resolved_agent.as_ref().map(|agent| agent.name.as_str());
    let explicit_agent_id = resolved_agent.as_ref().map(|agent| agent.id);
    let explicit_agent_skills = resolved_agent.as_ref().map(|agent| &agent.skills);
    let sql = format!(
        r#"SELECT t.id,t.title,owner_agent.name AS owner_persona,
                  owner_agent.capabilities AS owner_capabilities,
                  owner_agent.adapter_config AS owner_adapter_config,
                  t.priority,t.due_at,t.created_at,t.capability_refs,
                  (SELECT count(*)::bigint FROM task_dependencies d WHERE d.company_id=t.company_id AND d.depends_on_task_id=t.id) AS downstream_dependents,
                  (SELECT count(*)::bigint FROM agent_runs ar WHERE ar.company_id=t.company_id AND ar.task_id=t.id AND ar.status='error') AS failed_attempts,
                  (SELECT count(*)::bigint
                     FROM tasks active_task
                     CROSS JOIN LATERAL (
                       SELECT COALESCE(
                                CASE
                                  WHEN active_task.checked_out_by IS NOT NULL
                                   AND (active_task.checked_out_until IS NULL OR active_task.checked_out_until >= now())
                                  THEN active_task.checked_out_by
                                END,
                                active_task.owner_persona
                              ) AS agent_ref
                     ) active_identity
                     JOIN LATERAL (
                       SELECT candidate.id
                       FROM (
                         SELECT a.id,a.name,
                                count(*) FILTER (
                                  WHERE lower(a.name)=lower(active_identity.agent_ref)
                                ) OVER () AS folded_match_count,
                                COALESCE(bool_or(a.name=active_identity.agent_ref) FILTER (
                                  WHERE lower(a.name)=lower(active_identity.agent_ref)
                                ) OVER (),false) AS has_exact_match,
                                public.company_agent_ref_uuid(active_identity.agent_ref) AS parsed_id,
                                COALESCE(bool_or(a.id=public.company_agent_ref_uuid(active_identity.agent_ref)) OVER (),false) AS has_id_match
                         FROM company_agents a
                         WHERE a.company_id=active_task.company_id
                           AND a.status='active'
                           AND (lower(a.name)=lower(active_identity.agent_ref)
                                OR a.id=public.company_agent_ref_uuid(active_identity.agent_ref))
                       ) candidate
                       WHERE NOT (NOT candidate.has_exact_match AND candidate.folded_match_count>1)
                         AND (candidate.name=active_identity.agent_ref
                              OR (lower(candidate.name)=lower(active_identity.agent_ref)
                                  AND NOT candidate.has_exact_match
                                  AND candidate.folded_match_count=1)
                              OR (candidate.id=candidate.parsed_id
                                  AND candidate.folded_match_count=0))
                         AND (NOT candidate.has_id_match
                              OR candidate.folded_match_count=0
                              OR candidate.id=candidate.parsed_id)
                       ORDER BY CASE WHEN candidate.name=active_identity.agent_ref THEN 0 ELSE 1 END,
                                candidate.id
                       LIMIT 1
                     ) active_agent ON true
                     WHERE active_task.company_id=t.company_id
                       AND active_task.state='in_progress'
                       AND active_agent.id=COALESCE($3,owner_agent.id)) AS active_runs_for_owner,
                  (SELECT count(*)::bigint FROM agent_runs ar WHERE ar.company_id=t.company_id AND ar.status='running') AS active_company_runs,
                  (SELECT (p.autonomy_enabled AND NOT p.kill_switch) FROM company_autonomy_policies p WHERE p.company_id=t.company_id) AS autonomy_allowed,
                  (SELECT max_concurrent_runs::bigint FROM company_autonomy_policies p WHERE p.company_id=t.company_id) AS max_concurrent_runs,
                  (SELECT round(daily_budget_usd * 100)::bigint FROM company_autonomy_policies p WHERE p.company_id=t.company_id AND daily_budget_usd > 0) AS daily_budget_cents,
                  (SELECT COALESCE(round(sum(se.amount) * 100),0)::bigint FROM spend_events se WHERE se.company_id=t.company_id AND se.created_at >= date_trunc('day',now())) AS daily_spend_cents,
                  (SELECT a.budget_monthly_cents::bigint
                     FROM company_agents a
                    WHERE a.company_id=t.company_id
                      AND a.status='active'
                      AND a.budget_monthly_cents > 0
                      AND a.id=COALESCE($3,owner_agent.id)) AS agent_budget_cents,
                  (SELECT COALESCE(round(sum(se.amount) * 100),0)::bigint
                     FROM spend_events se
                    WHERE se.company_id=t.company_id
                      AND se.company_agent_id=COALESCE($3,owner_agent.id)
                      AND se.created_at >= date_trunc('month',now())) AS agent_spend_cents,
                  (SELECT count(*)::bigint
                     FROM spend_events se
                    WHERE se.company_id=t.company_id
                      AND se.company_agent_id IS NULL
                      AND se.agent_ref IS NOT NULL AND btrim(se.agent_ref)<>''
                      AND se.created_at >= date_trunc('month',now())) AS unresolved_agent_spend_events
                  ,bead.bead_id,
                  evidence.snapshot_digest AS bead_snapshot_digest,
                  evidence.captured_at AS bead_captured_at,
                  evidence.expires_at AS bead_expires_at,
                  evidence.gate_summary AS bead_gate_summary,
                  evidence.capacity_summary AS bead_capacity_summary,
                  evidence.source_revision AS bead_source_revision
           FROM tasks t
           LEFT JOIN LATERAL (
             SELECT candidate.id,candidate.name,candidate.capabilities,
                    candidate.adapter_config,candidate.budget_monthly_cents
             FROM (
               SELECT a.id,a.name,a.capabilities,a.adapter_config,a.budget_monthly_cents,
                      count(*) FILTER (
                        WHERE lower(a.name)=lower(t.owner_persona)
                      ) OVER () AS folded_match_count,
                      COALESCE(bool_or(a.name=t.owner_persona) FILTER (
                        WHERE lower(a.name)=lower(t.owner_persona)
                      ) OVER (),false) AS has_exact_match,
                      public.company_agent_ref_uuid(t.owner_persona) AS parsed_id,
                      COALESCE(bool_or(a.id=public.company_agent_ref_uuid(t.owner_persona)) OVER (),false) AS has_id_match
               FROM company_agents a
               WHERE a.company_id=t.company_id
                 AND a.status='active'
                 AND (lower(a.name)=lower(t.owner_persona)
                      OR a.id=public.company_agent_ref_uuid(t.owner_persona))
             ) candidate
             WHERE NOT (NOT candidate.has_exact_match AND candidate.folded_match_count>1)
               AND (candidate.name=t.owner_persona
                    OR (lower(candidate.name)=lower(t.owner_persona)
                        AND NOT candidate.has_exact_match
                        AND candidate.folded_match_count=1)
                    OR (candidate.id=candidate.parsed_id
                        AND candidate.folded_match_count=0))
               AND (NOT candidate.has_id_match
                    OR candidate.folded_match_count=0
                    OR candidate.id=candidate.parsed_id)
             ORDER BY CASE WHEN candidate.name=t.owner_persona THEN 0 ELSE 1 END,candidate.id
             LIMIT 1
           ) owner_agent ON true
           LEFT JOIN LATERAL (
             SELECT correlation.bead_id
             FROM bead_task_correlations correlation
             WHERE correlation.company_id=t.company_id AND correlation.task_id=t.id AND correlation.phase='linked'
             ORDER BY correlation.created_at DESC,correlation.id DESC LIMIT 1
           ) bead ON true
           LEFT JOIN LATERAL (
             SELECT snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision
             FROM company_flywheel_bead_evidence evidence
             WHERE evidence.company_id=t.company_id AND evidence.task_id=t.id AND evidence.bead_id=bead.bead_id
             ORDER BY evidence.captured_at DESC,evidence.id DESC LIMIT 1
           ) evidence ON true
           WHERE t.company_id=$1 AND t.state='open' AND t.requires_human=false
             AND (t.checked_out_by IS NULL OR t.checked_out_until < now())
             AND ($3 IS NOT NULL OR t.owner_persona IS NULL OR btrim(t.owner_persona)='' OR owner_agent.id IS NOT NULL)
             AND NOT EXISTS(SELECT 1 FROM agent_runs ar WHERE ar.company_id=t.company_id AND ar.task_id=t.id AND ar.status='running')
             AND NOT EXISTS(
                 SELECT 1
                 FROM ({effective_overrides}) effective
                 WHERE effective.task_id=t.id AND effective.action='hold'
             )
             AND {gate}
           ORDER BY t.priority DESC,t.created_at ASC LIMIT $2"#,
        gate = super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
        effective_overrides = super::task_admission::EFFECTIVE_OPERATOR_OVERRIDE_SQL,
    );
    let rows = sqlx::query_as::<_, CandidateRow>(&sql)
        .bind(company_id)
        .bind(limit.clamp(1, MAX_RECOMMENDATIONS))
        .bind(explicit_agent_id)
        .fetch_all(pool)
        .await?;
    let evaluated_at = Utc::now();
    let mut ranked: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let owner_skills = match (
                row.owner_capabilities.as_deref(),
                row.owner_adapter_config.as_ref(),
            ) {
                (capabilities, Some(adapter_config)) => {
                    Some(agent_skills(capabilities, &adapter_config.0))
                }
                _ => None,
            };
            score_candidate(
                row,
                canonical_agent_ref,
                explicit_agent_skills.or(owner_skills.as_ref()),
                evaluated_at,
            )
        })
        .collect();
    ranked.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.task_id.cmp(&right.task_id))
    });
    Ok(ranked)
}

async fn recommendations(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<RecommendationQuery>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let requested_agent = query
        .agent_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let resolved_agent = match requested_agent {
        Some(agent) => Some(
            resolve_active_agent(pool, company_id, agent)
                .await
                .map_err(|error| {
                    (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": error.to_string()})),
                    )
                })?
                .ok_or_else(|| {
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        Json(json!({"error":"active agent not found or ambiguous"})),
                    )
                })?,
        ),
        None => None,
    };
    let agent = resolved_agent.as_ref().map(|agent| agent.name.as_str());
    let rows = rank_ready_tasks(pool, company_id, agent, query.limit)
        .await
        .map_err(|error| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
    Ok(Json(json!({
        "schema": "hsm.flywheel.recommendations.v1",
        "company_id": company_id,
        "agent_ref": agent,
        "selector_version": SELECTOR_VERSION,
        "advisory_only": true,
        "recommendations": rows,
    })))
}

async fn record_selection(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RecordSelectionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let idempotency_key = body.idempotency_key.trim();
    if idempotency_key.is_empty()
        || idempotency_key.len() > MAX_IDEMPOTENCY_KEY_BYTES
        || !idempotency_key.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"idempotency_key must be 1..=256 printable non-space ASCII bytes"}),
            ),
        ));
    }
    let requested_agent = body
        .agent_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let (actor, auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    // Serialize equal keys before checking/recomputing. A concurrent retry
    // cannot mint another decision or governance receipt, and keys remain
    // tenant-scoped rather than globally guessable.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(company_id.to_string())
        .bind(idempotency_key)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let existing = sqlx::query_as::<_, ExistingDecision>(
        r#"SELECT id,receipt_id,task_id,agent_ref,company_agent_id,requested_agent_ref,created_by,recommendation
           FROM company_flywheel_selection_decisions
           WHERE company_id=$1 AND idempotency_key=$2"#,
    )
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    if let Some(existing) = existing {
        // New decisions have immutable agent identity, so preserve an omitted
        // request as exactly `None` even when owner resolution populated
        // `agent_ref`. Historical decisions have no immutable identity and can
        // only replay against their exact persisted agent_ref. Case-folding
        // here would let one exact-case principal reuse another principal's key.
        let persisted_request = if existing.company_agent_id.is_some() {
            existing.requested_agent_ref.as_deref()
        } else {
            existing
                .requested_agent_ref
                .as_deref()
                .or(existing.agent_ref.as_deref())
        };
        if existing.task_id != body.task_id
            || persisted_request != requested_agent
            || existing.created_by != actor
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"idempotency_key is bound to a different selection request"})),
            ));
        }
        tx.commit().await.map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
        return Ok(Json(json!({
            "schema":"hsm.flywheel.selection_decision.v1",
            "decision_id":existing.id,
            "receipt_id":existing.receipt_id,
            "recommendation":existing.recommendation.0,
            "advisory_only":true,
            "replayed":true,
        })));
    }
    let resolved_agent = match requested_agent {
        Some(agent) => Some(
            resolve_active_agent(pool, company_id, agent)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":error.to_string()})),
                    )
                })?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"active agent not found or ambiguous"})),
                    )
                })?,
        ),
        None => None,
    };
    let agent = resolved_agent.as_ref().map(|agent| agent.name.as_str());
    // The score is always recomputed by this server after retry serialization.
    // A caller can record an observation, never submit a score or take work.
    let recommendations = rank_ready_tasks(pool, company_id, agent, MAX_RECOMMENDATIONS)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let mut recommendation = recommendations
        .iter()
        .find(|candidate| candidate.task_id == body.task_id)
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({"error":"task is not currently recommendable"})),
            )
        })?;
    let decision_agent = match recommendation.agent_ref.as_deref() {
        Some(agent_ref) => Some(
            resolve_active_agent(pool, company_id, agent_ref)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":error.to_string()})),
                    )
                })?
                .ok_or_else(|| {
                    (
                        StatusCode::CONFLICT,
                        Json(json!({"error":"recommended agent identity is no longer unique and active"})),
                    )
                })?,
        ),
        None => None,
    };
    if let Some(decision_agent) = decision_agent.as_ref() {
        recommendation.agent_ref = Some(decision_agent.name.clone());
    }
    let context = super::flywheel_context::build_selector_context(
        pool,
        company_id,
        recommendation.task_id,
        recommendation.agent_ref.as_deref(),
        recommendation.evaluated_at,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":format!("selector context unavailable: {error}")})),
        )
    })?;
    recommendation.advisory_context_digest = Some(context.context_digest.clone());
    recommendation.advisory_context = Some(
        serde_json::to_value(context).unwrap_or_else(|_| json!({"error":"serialization_failed"})),
    );
    let admission_agent = recommendation.agent_ref.as_deref().unwrap_or(&actor);
    let admission = super::task_admission::check_task_readiness_tx(
        &mut tx,
        company_id,
        recommendation.task_id,
        admission_agent,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    if !matches!(
        admission,
        Ok(super::task_admission::TaskAdmissionKind::Fresh)
    ) {
        let reason = match admission {
            Ok(_) => "task_not_fresh",
            Err(refusal) => refusal.code(),
        };
        sqlx::query(
            r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
               VALUES($1,$2,'authored_flywheel_selection_refused','task',$3,$4,'warning','system')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(recommendation.task_id.to_string())
        .bind(SqlxJson(json!({
            "schema":"hsm.flywheel.selection_refusal.v1",
            "task_id":recommendation.task_id,
            "agent_ref":recommendation.agent_ref,
            "reason":reason,
        })))
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
        tx.commit().await.map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"selection refused","reason":reason})),
        ));
    }
    let governance = governance_context_tx(&mut tx, company_id, &actor, SCOPE_TASKS, auth.as_ref())
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let receipt_payload = with_governance(
        json!({
            "schema":"hsm.flywheel.selection_decision.v1",
            "task_id": recommendation.task_id,
            "agent_ref": recommendation.agent_ref,
            "selector_version": recommendation.selector_version,
            "score": recommendation.score,
            "advisory_only": true,
        }),
        &governance,
    );
    let origin = if matches!(
        governance.get("auth_mode").and_then(Value::as_str),
        Some("principal_token" | "internal_system")
    ) {
        "system"
    } else {
        "external"
    };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'authored_flywheel_selection_recorded','task',$3,$4,'info',$5)
           RETURNING id"#,
    )
    .bind(company_id).bind(&actor).bind(recommendation.task_id.to_string())
    .bind(SqlxJson(receipt_payload)).bind(origin).fetch_one(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
    let decision_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_selection_decisions
           (company_id,task_id,agent_ref,company_agent_id,requested_agent_ref,idempotency_key,selector_version,score,score_components,required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15) RETURNING id"#,
    )
    .bind(company_id).bind(recommendation.task_id).bind(&recommendation.agent_ref)
    .bind(decision_agent.as_ref().map(|agent| agent.id))
    .bind(requested_agent)
    .bind(idempotency_key).bind(recommendation.selector_version).bind(recommendation.score)
    .bind(SqlxJson(serde_json::to_value(&recommendation.score_components).unwrap_or_else(|_| json!([]))))
    .bind(SqlxJson(json!(recommendation.required_skills))).bind(SqlxJson(json!(recommendation.matched_skills)))
    .bind(&recommendation.capability_fit)
    .bind(SqlxJson(serde_json::to_value(&recommendation).unwrap_or_else(|_| json!({}))))
    .bind(&actor).bind(receipt_id)
    .fetch_one(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
    super::flywheel_dynamics::persist_selection_slate_tx(
        &mut tx,
        company_id,
        decision_id,
        recommendation.task_id,
        &recommendations,
    )
    .await
    .map_err(|error| db_err("persist flywheel selection slate", error))?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    Ok(Json(
        json!({"schema":"hsm.flywheel.selection_decision.v1","decision_id":decision_id,"receipt_id":receipt_id,"recommendation":recommendation,"advisory_only":true,"replayed":false}),
    ))
}

async fn record_bead_evidence(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RecordBeadEvidenceBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    if !super::bead_outbox::trusted_executor(&headers) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"trusted Beads executor credential required"})),
        ));
    }
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let bead_id = body.bead_id.trim();
    let source_revision = body.source_revision.trim();
    let now = Utc::now();
    let evidence_bytes = serde_json::to_vec(&json!({
        "gate_summary": &body.gate_summary,
        "capacity_summary": &body.capacity_summary,
    }))
    .map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    if bead_id.is_empty()
        || bead_id.len() > 128
        || source_revision.is_empty()
        || source_revision.len() > 256
        || !body.gate_summary.is_object()
        || !body.capacity_summary.is_object()
        || evidence_bytes.len() > MAX_BEAD_EVIDENCE_BYTES
        || body.captured_at > now + chrono::Duration::minutes(5)
        || body.expires_at <= now
        || body.expires_at <= body.captured_at
        || body.expires_at > body.captured_at + chrono::Duration::hours(24)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"bounded current Beads/bv evidence required"})),
        ));
    }
    let canonical = json!([
        "hsm.flywheel.bead_evidence.v1",
        company_id,
        bead_id,
        body.task_id,
        body.captured_at,
        body.expires_at,
        body.gate_summary,
        body.capacity_summary,
        source_revision,
    ]);
    let digest = format!("{:x}", Sha256::digest(canonical.to_string().as_bytes()));
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let task_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR KEY SHARE")
            .bind(company_id)
            .bind(body.task_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":error.to_string()})),
                )
            })?;
    if task_exists.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"task not found"})),
        ));
    }
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM bead_task_correlations WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND phase='linked')",
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(body.task_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
    if !linked {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"Bead evidence is not linked to this task"})),
        ));
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(company_id.to_string())
        .bind(bead_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    if let Some(existing) = sqlx::query_as::<_, BeadEvidenceRow>(
        "SELECT id,company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id,created_at FROM company_flywheel_bead_evidence WHERE company_id=$1 AND bead_id=$2 AND snapshot_digest=$3",
    )
    .bind(company_id).bind(bead_id).bind(&digest).fetch_optional(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))? {
        tx.commit().await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
        return Ok((StatusCode::OK, Json(json!({"evidence":existing,"created":false}))));
    }
    let recorded_by = "beads-evidence-executor";
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,'authored_flywheel_bead_evidence_recorded','bead',$3,$4,'info','system') RETURNING id",
    )
    .bind(company_id).bind(recorded_by).bind(bead_id)
    .bind(SqlxJson(json!({"schema":"hsm.flywheel.bead_evidence.v1","task_id":body.task_id,"snapshot_digest":digest,"captured_at":body.captured_at,"expires_at":body.expires_at,"source_revision":source_revision})))
    .fetch_one(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
    let evidence = sqlx::query_as::<_, BeadEvidenceRow>(
        r#"INSERT INTO company_flywheel_bead_evidence(company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
           RETURNING id,company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id,created_at"#,
    )
    .bind(company_id).bind(bead_id).bind(body.task_id).bind(&digest).bind(body.captured_at).bind(body.expires_at)
    .bind(SqlxJson(body.gate_summary)).bind(SqlxJson(body.capacity_summary)).bind(source_revision).bind(recorded_by).bind(receipt_id)
    .fetch_one(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"evidence":evidence,"created":true})),
    ))
}

fn claim_preparation_error(
    error: super::claim_preparation::ClaimPreparationError,
) -> (StatusCode, Json<Value>) {
    use super::claim_preparation::ClaimPreparationError;

    match error {
        ClaimPreparationError::BadRequest(message) => {
            (StatusCode::BAD_REQUEST, Json(json!({"error":message})))
        }
        ClaimPreparationError::NotFound(message) => {
            (StatusCode::NOT_FOUND, Json(json!({"error":message})))
        }
        ClaimPreparationError::Forbidden(message) => {
            (StatusCode::FORBIDDEN, Json(json!({"error":message})))
        }
        ClaimPreparationError::Conflict { message, reason } => (
            StatusCode::CONFLICT,
            Json(json!({"error":message,"reason":reason})),
        ),
        ClaimPreparationError::Internal(message) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":message})),
        ),
    }
}

async fn lock_claim_task_before_auth(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":error.to_string()})),
                )
            })?;
    if found.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"task not found"})),
        ));
    }
    Ok(())
}

async fn authenticated_claim_actor(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<super::work_package_governance::AuthenticatedCompanyAgent, (StatusCode, Json<Value>)> {
    super::work_package_governance::require_company_agent_principal_tx(tx, company_id, headers)
        .await
}

async fn finish_claim_preparation(
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    result: Result<
        super::claim_preparation::ClaimPreparationOutcome,
        super::claim_preparation::ClaimPreparationError,
    >,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    match result {
        Ok(outcome) => {
            tx.commit().await.map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":error.to_string()})),
                )
            })?;
            Ok(prepared_claim_response(outcome))
        }
        Err(error) => {
            let has_refusal_receipt = matches!(
                error,
                super::claim_preparation::ClaimPreparationError::Conflict {
                    reason: Some(_),
                    ..
                }
            );
            if has_refusal_receipt {
                tx.commit().await.map_err(|commit_error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":commit_error.to_string()})),
                    )
                })?;
            }
            Err(claim_preparation_error(error))
        }
    }
}

fn prepared_claim_response(
    outcome: super::claim_preparation::ClaimPreparationOutcome,
) -> (StatusCode, Json<Value>) {
    let status = if outcome.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    (
        status,
        Json(json!({
            "operation":outcome.operation,
            "created":outcome.created,
            "task_mutated":false,
            "next":"trusted executor must run br claim and observe the outbox result",
        })),
    )
}

async fn prepare_claim_offer(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<DirectClaimOfferBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    super::work_package_governance::precheck_company_agent_principal_tx(
        &mut tx, company_id, &headers,
    )
    .await?;
    lock_claim_task_before_auth(&mut tx, company_id, body.task_id).await?;
    let authenticated = authenticated_claim_actor(&mut tx, company_id, &headers).await?;
    let outcome = super::claim_preparation::prepare_claim_tx(
        &mut tx,
        super::claim_preparation::ClaimPreparationRequest {
            company_id,
            task_id: body.task_id,
            bead_id: &body.bead_id,
            idempotency_key: &body.idempotency_key,
            actor: &authenticated.actor,
            principal_token_id: authenticated.principal_token_id,
            principal_id: authenticated.principal_id,
            selection_decision_id: body.selection_decision_id,
            not_after: None,
        },
    )
    .await;
    finish_claim_preparation(tx, outcome).await
}

async fn prepare_selected_claim_shared(
    State(st): State<ConsoleState>,
    Path((company_id, decision_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<PrepareClaimBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    super::work_package_governance::precheck_company_agent_principal_tx(
        &mut tx, company_id, &headers,
    )
    .await?;
    // The recommendation contributes only its immutable Bead identity as
    // guided provenance. Score, rank, ordering, gate projections, and all
    // other selector output remain non-authoritative for claim legality.
    let (task_id, decision_bead_id): (Uuid, Option<String>) = sqlx::query_as(
        r#"SELECT task_id,recommendation->'bead_evidence'->>'bead_id'
           FROM company_flywheel_selection_decisions WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(decision_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"selection decision not found"})),
        )
    })?;
    lock_claim_task_before_auth(&mut tx, company_id, task_id).await?;
    let authenticated = authenticated_claim_actor(&mut tx, company_id, &headers).await?;
    let decision_bead_id = decision_bead_id
        .filter(|bead_id| !bead_id.trim().is_empty())
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({"error":"selection decision has no immutable Bead provenance"})),
            )
        })?;
    let bead_id = if let Some(requested_bead_id) = body.bead_id.as_deref() {
        let requested_bead_id = requested_bead_id.trim();
        if requested_bead_id != decision_bead_id {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":"requested Bead does not match selection decision provenance"}),
                ),
            ));
        }
        requested_bead_id.to_string()
    } else {
        decision_bead_id
    };
    let outcome = super::claim_preparation::prepare_claim_tx(
        &mut tx,
        super::claim_preparation::ClaimPreparationRequest {
            company_id,
            task_id,
            bead_id: &bead_id,
            idempotency_key: &body.idempotency_key,
            actor: &authenticated.actor,
            principal_token_id: authenticated.principal_token_id,
            principal_id: authenticated.principal_id,
            selection_decision_id: Some(decision_id),
            not_after: None,
        },
    )
    .await;
    finish_claim_preparation(tx, outcome).await
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/flywheel/recommendations",
            get(recommendations),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/selection-decisions",
            post(record_selection),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/bead-evidence",
            post(record_bead_evidence),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/selection-decisions/:decision_id/prepare-claim",
            post(prepare_selected_claim_shared),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/claim-offers",
            post(prepare_claim_offer),
        )
}

#[cfg(test)]
#[path = "flywheel_selector/slate_integrity_tests.rs"]
mod slate_integrity_tests;

#[cfg(test)]
#[path = "flywheel_selector/claim_preparation_tests.rs"]
mod claim_preparation_tests;

#[cfg(test)]
#[path = "flywheel_selector/decision_identity_tests.rs"]
mod decision_identity_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{Method, Request},
    };
    use tower::ServiceExt;

    pub(super) async fn selection_request(
        state: ConsoleState,
        company_id: Uuid,
        body: Value,
    ) -> (StatusCode, Value) {
        let response = router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!(
                        "/api/company/companies/{company_id}/flywheel/selection-decisions"
                    ))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    pub(super) async fn bead_evidence_request(
        state: ConsoleState,
        company_id: Uuid,
        body: Value,
        authenticated: bool,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/api/company/companies/{company_id}/flywheel/bead-evidence"
            ))
            .header("content-type", "application/json");
        if authenticated {
            request = request.header("x-hsm-beads-outbox-executor", "test-beads-executor");
        }
        let response = router()
            .with_state(state)
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    pub(super) async fn claim_request(
        state: ConsoleState,
        company_id: Uuid,
        decision_id: Uuid,
        idempotency_key: &str,
        principal_token: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/api/company/companies/{company_id}/flywheel/selection-decisions/{decision_id}/prepare-claim"
            ))
            .header("content-type", "application/json");
        if let Some(token) = principal_token {
            request = request.header("x-hsm-principal-token", token);
        }
        let response = router()
            .with_state(state)
            .oneshot(
                request
                    .body(Body::from(
                        json!({"idempotency_key":idempotency_key}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    pub(super) async fn direct_claim_request(
        state: ConsoleState,
        company_id: Uuid,
        body: Value,
        principal_token: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/api/company/companies/{company_id}/flywheel/claim-offers"
            ))
            .header("content-type", "application/json");
        if let Some(token) = principal_token {
            request = request.header("x-hsm-principal-token", token);
        }
        let response = router()
            .with_state(state)
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[test]
    fn required_skill_parser_is_bounded_to_declared_skill_refs() {
        let skills = required_skills(&json!([
            {"kind":"skill","ref":"Rust"},
            {"kind":"tool","ref":"shell"},
            {"kind":"skill","ref":"rust"},
            {"kind":"skill","ref":""}
        ]));
        assert_eq!(skills, vec!["rust"]);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selector_excludes_blocked_human_and_capability_mismatched_work(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-selector','Flywheel Selector') RETURNING id",
        )
        .fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_agents(company_id,name,capabilities) VALUES($1,'rust-agent','rust,sql')")
            .bind(company_id).execute(&pool).await.unwrap();
        let ready: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,priority,display_number,capability_refs) VALUES($1,'Ready','open',10,1,'[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let blocked: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,priority,display_number) VALUES($1,'Blocked','open',99,2) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,requires_human) VALUES($1,'Predecessor','open',3,true) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id) VALUES($1,$2,$3)",
        )
        .bind(company_id)
        .bind(blocked)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO tasks(company_id,title,state,priority,display_number,requires_human) VALUES($1,'Human','open',99,4,true)")
            .bind(company_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO tasks(company_id,title,state,priority,display_number,capability_refs) VALUES($1,'Python','open',99,5,'[{\"kind\":\"skill\",\"ref\":\"python\"}]')")
            .bind(company_id).execute(&pool).await.unwrap();

        let ranked = rank_ready_tasks(&pool, company_id, Some("rust-agent"), 20)
            .await
            .unwrap();
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].task_id, ready);
        assert_eq!(ranked[0].capability_fit, "exact");
        assert!(ranked[0].advisory_only);
        assert!(
            rank_ready_tasks(&pool, company_id, Some("missing-agent"), 20)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selector_refuses_uuid_shaped_name_that_conflicts_with_an_agent_id(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-uuid-name-conflict','Flywheel UUID Name Conflict') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let id_interpretation: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
            .bind(company_id)
            .bind(id_interpretation.to_string())
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        assert!(
            rank_ready_tasks(&pool, company_id, Some(&id_interpretation.to_string()), 20)
                .await
                .unwrap()
                .is_empty(),
            "ambiguous name/UUID identity must fail closed before selection"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selector_refuses_implicit_uuid_shaped_owner_that_conflicts_with_an_agent_id(
        pool: PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-implicit-uuid-name-conflict','Flywheel Implicit UUID Name Conflict') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let id_interpretation: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
            .bind(company_id)
            .bind(id_interpretation.to_string())
            .execute(&pool)
            .await
            .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();

        let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
        assert!(
            ranked.iter().all(|candidate| candidate.task_id != task_id),
            "ambiguous implicit owner identity must fail closed before selection"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selector_refuses_implicit_simple_uuid_owner_conflict(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-implicit-simple-uuid-conflict','Flywheel Implicit Simple UUID Conflict') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let id_interpretation: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let simple = id_interpretation.simple().to_string();
        let parsed: (
            Option<Uuid>,
            Option<Uuid>,
            Option<Uuid>,
            Option<Uuid>,
            Option<Uuid>,
            Option<Uuid>,
        ) = sqlx::query_as(
            r#"SELECT public.company_agent_ref_uuid($1),
                      public.company_agent_ref_uuid($2),
                      public.company_agent_ref_uuid($3),
                      public.company_agent_ref_uuid($4),
                      public.company_agent_ref_uuid($5),
                      public.company_agent_ref_uuid($6)"#,
        )
        .bind(id_interpretation.to_string())
        .bind(&simple)
        .bind(format!("{{{id_interpretation}}}"))
        .bind(format!("urn:uuid:{id_interpretation}"))
        .bind(format!("{{{simple}}}"))
        .bind(format!("URN:UUID:{id_interpretation}"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(parsed.0, Some(id_interpretation));
        assert_eq!(parsed.1, Some(id_interpretation));
        assert_eq!(parsed.2, Some(id_interpretation));
        assert_eq!(parsed.3, Some(id_interpretation));
        assert_eq!(parsed.4, None, "braced simple UUID is not accepted by Rust");
        assert_eq!(
            parsed.5, None,
            "uppercase URN prefix is not accepted by Rust"
        );
        sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
            .bind(company_id)
            .bind(&simple)
            .execute(&pool)
            .await
            .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(&simple)
        .fetch_one(&pool)
        .await
        .unwrap();

        let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
        assert!(ranked.iter().all(|candidate| candidate.task_id != task_id));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selector_evaluates_the_assigned_active_agents_capabilities_by_default(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-owner-fit','Flywheel Owner Fit') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,capabilities,adapter_config) VALUES($1,'rust-agent','rust','{\"paperclip\":{\"skills\":[\"sql\"]}}')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let exact: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Exact','open',1,'rust-agent','[{\"kind\":\"skill\",\"ref\":\"sql\"}]') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let missing: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Missing','open',2,'rust-agent','[{\"kind\":\"skill\",\"ref\":\"python\"}]') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
        let exact = ranked.iter().find(|row| row.task_id == exact).unwrap();
        assert_eq!(exact.agent_ref.as_deref(), Some("rust-agent"));
        assert_eq!(exact.capability_fit, "exact");
        assert_eq!(exact.matched_skills, vec!["sql"]);
        let missing = ranked.iter().find(|row| row.task_id == missing).unwrap();
        assert_eq!(missing.agent_ref.as_deref(), Some("rust-agent"));
        assert_eq!(missing.capability_fit, "missing_required_skill");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selector_enforces_configured_capacity_and_budget_without_soft_scoring(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-constraints','Flywheel Constraints') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,10)")
            .bind(company_id).execute(&pool).await.unwrap();
        let agent_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'worker-a','active',1000) RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let ready: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,'worker-a') RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
        let active: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Active','in_progress',2,'worker-a') RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm')")
            .bind(company_id).bind(active).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'worker-a','llm',0.50)")
            .bind(company_id).bind(agent_id).execute(&pool).await.unwrap();

        let available = rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
            .await
            .unwrap();
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].task_id, ready);
        for component in available[0].score_components.iter().filter(|component| {
            matches!(
                component.name,
                "company_capacity" | "company_daily_budget_cents" | "agent_monthly_budget_cents"
            )
        }) {
            assert_eq!(component.contribution, 0, "constraint cannot buy rank");
            assert!(component.detail.contains("status=available"));
        }

        sqlx::query(
            "UPDATE company_autonomy_policies SET max_concurrent_runs=1 WHERE company_id=$1",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
            .await
            .unwrap()
            .is_empty());

        sqlx::query("UPDATE company_autonomy_policies SET max_concurrent_runs=2,daily_budget_usd=0.25 WHERE company_id=$1")
            .bind(company_id).execute(&pool).await.unwrap();
        assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
            .await
            .unwrap()
            .is_empty());

        sqlx::query("UPDATE company_autonomy_policies SET daily_budget_usd=10 WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE company_agents SET budget_monthly_cents=25 WHERE company_id=$1 AND name='worker-a'")
            .bind(company_id).execute(&pool).await.unwrap();
        assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
            .await
            .unwrap()
            .is_empty());

        sqlx::query("UPDATE company_agents SET budget_monthly_cents=1000 WHERE company_id=$1 AND name='worker-a'")
            .bind(company_id).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'retired-or-reused-worker','llm',0.01)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
                .await
                .unwrap()
                .is_empty(),
            "unresolved current-month agent spend must fail closed before ranking"
        );
        sqlx::query("DELETE FROM spend_events WHERE company_id=$1 AND company_agent_id IS NULL")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE company_autonomy_policies SET kill_switch=true WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(rank_ready_tasks(&pool, company_id, Some("worker-a"), 20)
            .await
            .unwrap()
            .is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn bead_evidence_is_executor_attested_bounded_current_and_append_only(pool: PgPool) {
        use crate::company_os::bead_correlation::link_bead_to_task;

        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-bead-evidence','Flywheel Bead Evidence') RETURNING id",
        )
        .fetch_one(&pool).await.unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1) RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-flywheel-bead-evidence"),
            Some(pool.clone()),
        );
        let now = Utc::now();
        let body = json!({
            "bead_id":"hsm-selector-evidence",
            "task_id":task_id,
            "captured_at":now,
            "expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"bv_drift":"pass","critical":0,"warning":1},
            "capacity_summary":{"agents":2,"estimated_days":1.5},
            "source_revision":"beads-history:abc123"
        });
        let (unauthorized, _) =
            bead_evidence_request(state.clone(), company_id, body.clone(), false).await;
        assert_eq!(unauthorized, StatusCode::UNAUTHORIZED);
        let (unlinked, _) =
            bead_evidence_request(state.clone(), company_id, body.clone(), true).await;
        assert_eq!(unlinked, StatusCode::CONFLICT);

        link_bead_to_task(
            &pool,
            company_id,
            "hsm-selector-evidence",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let (created, first) =
            bead_evidence_request(state.clone(), company_id, body.clone(), true).await;
        assert_eq!(created, StatusCode::CREATED, "{first}");
        assert_eq!(first["created"], true);
        let evidence_id: Uuid = serde_json::from_value(first["evidence"]["id"].clone()).unwrap();
        let digest = first["evidence"]["snapshot_digest"].as_str().unwrap();
        assert_eq!(digest.len(), 64);

        let (replayed, second) = bead_evidence_request(state, company_id, body, true).await;
        assert_eq!(replayed, StatusCode::OK);
        assert_eq!(second["created"], false);
        assert_eq!(second["evidence"]["id"], first["evidence"]["id"]);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_bead_evidence_recorded'",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(receipts, 1);

        let ranked = rank_ready_tasks(&pool, company_id, None, 20).await.unwrap();
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].bead_evidence.status, "current");
        assert_eq!(
            ranked[0].bead_evidence.snapshot_digest.as_deref(),
            Some(digest)
        );
        assert_eq!(
            ranked[0].bead_evidence.gate_summary.as_ref().unwrap()["bv_drift"],
            "pass"
        );

        assert!(sqlx::query(
            "UPDATE company_flywheel_bead_evidence SET source_revision='forged' WHERE id=$1"
        )
        .bind(evidence_id)
        .execute(&pool)
        .await
        .is_err());
        assert!(
            sqlx::query("DELETE FROM company_flywheel_bead_evidence WHERE id=$1")
                .bind(evidence_id)
                .execute(&pool)
                .await
                .is_err()
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selection_decision_is_atomic_idempotent_and_append_only(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-decision','Flywheel Decision') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-flywheel-decision"),
            Some(pool.clone()),
        );
        let body = json!({"task_id":task_id,"idempotency_key":"selection-1"});
        let (status, first) = selection_request(state.clone(), company_id, body.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["replayed"], false);
        assert_eq!(first["recommendation"]["task_id"], json!(task_id));
        assert_eq!(
            first["recommendation"]["advisory_context"]["authoritative_for_admission"],
            false
        );
        assert_eq!(
            first["recommendation"]["advisory_context"]["promotion_gate"],
            "required_before_model_signal_use"
        );
        assert_eq!(
            first["recommendation"]["advisory_context_digest"]
                .as_str()
                .map(str::len),
            Some(64)
        );
        let decision_id: Uuid = serde_json::from_value(first["decision_id"].clone()).unwrap();
        let receipt_id: Uuid = serde_json::from_value(first["receipt_id"].clone()).unwrap();

        let (status, replay) = selection_request(state.clone(), company_id, body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["decision_id"], first["decision_id"]);
        assert_eq!(replay["receipt_id"], first["receipt_id"]);

        let (status, conflict) = selection_request(
            state,
            company_id,
            json!({"task_id":task_id,"idempotency_key":"selection-1","actor":"another-operator"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            conflict["error"],
            "idempotency_key is bound to a different selection request"
        );
        let decision_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_selection_recorded'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(decision_count, 1);
        assert_eq!(receipt_count, 1);
        let update =
            sqlx::query("UPDATE company_flywheel_selection_decisions SET score=0 WHERE id=$1")
                .bind(decision_id)
                .execute(&pool)
                .await;
        assert!(update.is_err(), "decision rows must be append-only");
        let delete = sqlx::query("DELETE FROM company_flywheel_selection_decisions WHERE id=$1")
            .bind(decision_id)
            .execute(&pool)
            .await;
        assert!(delete.is_err(), "decision rows must be append-only");
        let linked_receipt: Uuid = sqlx::query_scalar(
            "SELECT receipt_id FROM company_flywheel_selection_decisions WHERE id=$1",
        )
        .bind(decision_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(linked_receipt, receipt_id);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selection_decision_rejects_cross_tenant_task_without_evidence(pool: PgPool) {
        let source_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-source','Flywheel Source') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let foreign_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-foreign','Flywheel Foreign') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let foreign_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Foreign','open',1) RETURNING id",
        )
        .bind(foreign_company)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-flywheel-cross-tenant"),
            Some(pool.clone()),
        );
        let (status, body) = selection_request(
            state,
            source_company,
            json!({"task_id":foreign_task,"idempotency_key":"foreign-selection"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "task is not currently recommendable");
        let decisions: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
        )
        .bind(source_company)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_selection_recorded'",
        )
        .bind(source_company)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(decisions, 0);
        assert_eq!(receipts, 0);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn selection_decision_receipt_failure_rolls_back_the_decision(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-atomic','Flywheel Atomic') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Ready','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::raw_sql(
            r#"CREATE FUNCTION fail_flywheel_selection_receipt() RETURNS trigger AS $$
               BEGIN
                   IF NEW.action = 'authored_flywheel_selection_recorded' THEN
                       RAISE EXCEPTION 'forced flywheel receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER fail_flywheel_selection_receipt
               BEFORE INSERT ON governance_events
               FOR EACH ROW EXECUTE FUNCTION fail_flywheel_selection_receipt();"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-flywheel-atomic"),
            Some(pool.clone()),
        );
        let (status, _) = selection_request(
            state,
            company_id,
            json!({"task_id":task_id,"idempotency_key":"receipt-failure"}),
        )
        .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let decisions: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_selection_recorded'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(decisions, 0);
        assert_eq!(receipts, 0);
    }
}
