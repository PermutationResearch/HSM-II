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
use sqlx::{FromRow, PgConnection, PgPool, Postgres, Transaction};
use std::collections::BTreeSet;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{
    governance_context_tx, with_governance, SCOPE_TASKS, SCOPE_VALIDATION,
};
use super::{db_err, no_db, verify_company};

pub(crate) mod canary;
pub(crate) mod choice_classes;
pub(crate) mod exploration;
pub(crate) mod promotion;

pub const SELECTOR_VERSION: &str = "hsm.flywheel.selector.v1";
const MAX_RECOMMENDATIONS: i64 = 50;
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;
const MAX_BEAD_EVIDENCE_BYTES: usize = 32 * 1024;

pub(super) fn valid_beads_source_revision(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("beads-snapshot-sha256:") else {
        return false;
    };
    let Some((snapshot_digest, epoch_digest)) = rest.split_once(";epoch-sha256:") else {
        return false;
    };
    [snapshot_digest, epoch_digest].iter().all(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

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
    canonical_status: String,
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
    canonical_status: String,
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

#[derive(Debug, Deserialize)]
struct RecordProjectionReconciliationEventBody {
    reconciliation_id: Uuid,
    event_type: String,
    #[serde(default)]
    source_revision: Option<String>,
    #[serde(default)]
    summary: Value,
    #[serde(default)]
    error_class: Option<String>,
}

#[derive(Debug, FromRow, Serialize)]
struct ProjectionReconciliationEventRow {
    id: Uuid,
    company_id: Uuid,
    reconciliation_id: Uuid,
    event_type: String,
    source_revision: Option<String>,
    summary: SqlxJson<Value>,
    error_class: Option<String>,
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
    author_principal_kind: Option<String>,
    author_principal_id: Option<Uuid>,
    author_principal_token_id: Option<Uuid>,
    recommendation: SqlxJson<Value>,
}

#[derive(Debug, FromRow)]
struct SelectionAuthorIdentity {
    principal_token_id: Uuid,
    principal_kind: String,
    principal_id: Uuid,
}

fn is_selection_author_lifecycle_error(code: Option<&str>, message: &str) -> bool {
    matches!(code, Some("23503"))
        && matches!(
            message,
            "selection decision author token is not active and identity-bound"
                | "selection decision author principal is not active in this tenant"
        )
}

fn selection_author_insert_error(error: sqlx::Error) -> (StatusCode, Json<Value>) {
    let lifecycle_refusal = match &error {
        sqlx::Error::Database(database) => {
            is_selection_author_lifecycle_error(database.code().as_deref(), database.message())
        }
        _ => false,
    };
    if lifecycle_refusal {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error":"invalid, expired, revoked, or inactive selection author identity"
            })),
        );
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":"failed to persist flywheel selection decision"})),
    )
}

async fn authenticated_selection_author_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    auth: Option<&Value>,
) -> Result<SelectionAuthorIdentity, (StatusCode, Json<Value>)> {
    let principal_token_id = auth
        .and_then(|value| value.get("principal_token_id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "error":"authenticated selection author required",
                    "message":"selection decisions require x-hsm-principal-token"
                })),
            )
        })?;
    sqlx::query_as::<_, SelectionAuthorIdentity>(
        // Through a SECURITY DEFINER routine: the row lock needs UPDATE
        // privilege, which hsm-7pr8 slice 2 revoked from the runtime role.
        "SELECT principal_token_id,principal_kind,principal_id
           FROM company_selection_author_lock($1,$2)",
    )
    .bind(company_id)
    .bind(principal_token_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?
    .ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"active immutable selection author identity required"})),
        )
    })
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) canary: Option<canary::CanarySelectionMetadata>,
}

#[derive(Clone, Debug)]
pub(crate) struct RankedReadyTasks {
    pub recommendations: Vec<FlywheelRecommendation>,
    pub eligible_candidate_count: i32,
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
    super::capability_integrity::required_capability_refs(capability_refs)
        .into_iter()
        .filter(|entry| entry.kind == "skill")
        .map(|entry| entry.reference)
        .collect()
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
    let matched: Vec<String> = candidate_agent_skills
        .map(|skills| {
            required
                .iter()
                .filter(|skill| skills.contains(*skill))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let capability_fit = if required.is_empty() {
        "not_required".to_string()
    } else if candidate_agent_skills.is_none() {
        "not_evaluated".to_string()
    } else if matched.len() == required.len() {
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
        canary: None,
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

async fn resolve_active_agent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<Option<ResolvedActiveAgent>, sqlx::Error> {
    let Some(identity) =
        super::spend_identity::resolve_active_spend_agent_tx(tx, company_id, agent_ref).await?
    else {
        return Ok(None);
    };
    let row: Option<(String, Option<String>, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT name,capabilities,adapter_config FROM company_agents
           WHERE company_id=$1 AND id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(identity.id)
    .fetch_optional(&mut **tx)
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

pub(crate) async fn rank_ready_tasks_with_total(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: Option<&str>,
    limit: i64,
) -> Result<RankedReadyTasks, sqlx::Error> {
    let returned_limit = limit.clamp(1, MAX_RECOMMENDATIONS);
    let resolved_agent = match agent_ref.map(str::trim).filter(|value| !value.is_empty()) {
        Some(agent) => match resolve_active_agent(pool, company_id, agent).await? {
            Some(agent) => Some(agent),
            None => {
                return Ok(RankedReadyTasks {
                    recommendations: Vec::new(),
                    eligible_candidate_count: 0,
                });
            }
        },
        None => None,
    };
    let mut connection = pool.acquire().await?;
    rank_ready_tasks_with_total_connection(
        &mut connection,
        company_id,
        resolved_agent,
        returned_limit,
    )
    .await
}

async fn rank_ready_tasks_with_total_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_ref: Option<&str>,
    limit: i64,
) -> Result<RankedReadyTasks, sqlx::Error> {
    let returned_limit = limit.clamp(1, MAX_RECOMMENDATIONS);
    let resolved_agent = match agent_ref.map(str::trim).filter(|value| !value.is_empty()) {
        Some(agent) => match resolve_active_agent_tx(tx, company_id, agent).await? {
            Some(agent) => Some(agent),
            None => {
                return Ok(RankedReadyTasks {
                    recommendations: Vec::new(),
                    eligible_candidate_count: 0,
                });
            }
        },
        None => None,
    };
    rank_ready_tasks_with_total_connection(tx, company_id, resolved_agent, returned_limit).await
}

async fn rank_ready_tasks_with_total_connection(
    connection: &mut PgConnection,
    company_id: Uuid,
    resolved_agent: Option<ResolvedActiveAgent>,
    returned_limit: i64,
) -> Result<RankedReadyTasks, sqlx::Error> {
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
                       AND active_agent.id=COALESCE($2,owner_agent.id)) AS active_runs_for_owner,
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
                      AND a.id=COALESCE($2,owner_agent.id)) AS agent_budget_cents,
                  (SELECT COALESCE(round(sum(se.amount) * 100),0)::bigint
                     FROM spend_events se
                    WHERE se.company_id=t.company_id
                      AND se.company_agent_id=COALESCE($2,owner_agent.id)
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
             AND ($2 IS NOT NULL OR t.owner_persona IS NULL OR btrim(t.owner_persona)='' OR owner_agent.id IS NOT NULL)
             AND NOT EXISTS(SELECT 1 FROM agent_runs ar WHERE ar.company_id=t.company_id AND ar.task_id=t.id AND ar.status='running')
             AND NOT EXISTS(
                 SELECT 1
                 FROM ({effective_overrides}) effective
                 WHERE effective.task_id=t.id AND effective.action='hold'
             )
             AND {gate}
           ORDER BY t.priority DESC,t.created_at ASC"#,
        gate = super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
        effective_overrides = super::task_admission::EFFECTIVE_OPERATOR_OVERRIDE_SQL,
    );
    let rows = sqlx::query_as::<_, CandidateRow>(&sql)
        .bind(company_id)
        .bind(explicit_agent_id)
        .fetch_all(&mut *connection)
        .await?;
    // Use the authoritative ledger clock for every persisted/evaluated boundary.
    // A host clock can trail PostgreSQL enough for a row returned above to have
    // `created_at > evaluated_at`, which makes the subsequent as-of context
    // projection incorrectly report that the ranked task does not exist.
    let evaluated_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *connection)
        .await?;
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
    let eligible_candidate_count = i32::try_from(ranked.len()).map_err(|_| {
        sqlx::Error::Protocol("eligible selector frontier exceeds evidence integer range".into())
    })?;
    ranked.truncate(returned_limit as usize);
    Ok(RankedReadyTasks {
        recommendations: ranked,
        eligible_candidate_count,
    })
}

pub(crate) async fn rank_ready_tasks(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: Option<&str>,
    limit: i64,
) -> Result<Vec<FlywheelRecommendation>, sqlx::Error> {
    Ok(
        rank_ready_tasks_with_total(pool, company_id, agent_ref, limit)
            .await?
            .recommendations,
    )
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
    let ranked = rank_ready_tasks_with_total(pool, company_id, agent, query.limit)
        .await
        .map_err(|error| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
        })?;
    let truncated = ranked.eligible_candidate_count > ranked.recommendations.len() as i32;
    let truncation_rule = if truncated {
        json!({
            "kind":"top_k_score_desc_task_id_asc",
            "limit":ranked.recommendations.len(),
            "eligible_total":ranked.eligible_candidate_count,
            "omitted_count":ranked.eligible_candidate_count-ranked.recommendations.len() as i32,
        })
    } else {
        json!({"kind":"complete_eligible_slate"})
    };
    Ok(Json(json!({
        "schema": "hsm.flywheel.recommendations.v1",
        "company_id": company_id,
        "agent_ref": agent,
        "selector_version": SELECTOR_VERSION,
        "advisory_only": true,
        "eligible_candidate_count": ranked.eligible_candidate_count,
        "returned_candidate_count": ranked.recommendations.len(),
        "truncated": truncated,
        "truncation_rule": truncation_rule,
        "recommendations": ranked.recommendations,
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
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_VALIDATION).await?;
    let (actor, admission_governance) = match super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        SCOPE_VALIDATION,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err((status, Json(refusal))) => {
            // The guard's tx rolls back with this error, so the receipt must
            // go through the pool (hsm-refusal-receipts-g3ki). Only the
            // identified-principal delegation denial is receipted; anonymous
            // transport failures are noise, not governance decisions.
            if status == StatusCode::FORBIDDEN {
                drop(tx);
                let denied_actor = refusal["actor"].as_str().unwrap_or("unknown");
                let write = sqlx::query(
                    r#"INSERT INTO governance_events
                       (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                       VALUES($1,$2,'delegation_refused','flywheel_selection',$3,$4,'warning','system')"#,
                )
                .bind(company_id)
                .bind(denied_actor)
                .bind(body.task_id.to_string())
                .bind(SqlxJson(json!({
                    "reason": refusal["code"].as_str().unwrap_or("delegation_required"),
                    "scope": refusal["scope"],
                    "http_status": status.as_u16(),
                    "detail": refusal,
                })))
                .execute(pool)
                .await;
                if let Err(error) = write {
                    tracing::warn!(%company_id, %error, "selection delegation refusal receipt append failed");
                }
            }
            return Err((status, Json(refusal)));
        }
    };
    let claimed_actor = body.actor.as_deref().unwrap_or("").trim();
    if !claimed_actor.is_empty() && claimed_actor != "operator" && claimed_actor != actor {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "actor does not match authenticated principal" })),
        ));
    }
    let author =
        authenticated_selection_author_tx(&mut tx, company_id, Some(&admission_governance)).await?;
    let receipt_auth = json!({
        "auth_mode": admission_governance.get("auth_mode").cloned().unwrap_or(Value::Null),
        "principal_token_id": admission_governance
            .get("principal_token_id")
            .cloned()
            .unwrap_or(Value::Null),
        "authenticated_principal": actor,
    });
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
        r#"SELECT id,receipt_id,task_id,agent_ref,company_agent_id,requested_agent_ref,
                  author_principal_kind,author_principal_id,
                  author_principal_token_id,recommendation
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
        let (Some(existing_author_kind), Some(existing_author_id), Some(_)) = (
            existing.author_principal_kind.as_deref(),
            existing.author_principal_id,
            existing.author_principal_token_id,
        ) else {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"historical selection decision cannot be replayed without immutable author identity"
                })),
            ));
        };
        if existing_author_kind != author.principal_kind
            || existing_author_id != author.principal_id
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"idempotency_key is bound to a different selection author"
                })),
            ));
        }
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
        let persisted_requested_task_id = existing
            .recommendation
            .0
            .pointer("/canary/requestedTaskId")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .unwrap_or(existing.task_id);
        if persisted_requested_task_id != body.task_id || persisted_request != requested_agent {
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
            resolve_active_agent_tx(&mut tx, company_id, agent)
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
    let ranked = rank_ready_tasks_with_total_tx(&mut tx, company_id, agent, MAX_RECOMMENDATIONS)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let recommendations = ranked.recommendations;
    let eligible_candidate_count = ranked.eligible_candidate_count;
    let canary_plan =
        canary::plan_assignment_tx(&mut tx, company_id, body.task_id, &recommendations)
            .await
            .map_err(|error| db_err("plan flywheel near-tie canary", error))?;
    let selected_task_id = canary_plan
        .as_ref()
        .map(|plan| plan.chosen_task_id)
        .unwrap_or(body.task_id);
    let mut recommendation = recommendations
        .iter()
        .find(|candidate| candidate.task_id == selected_task_id)
        .cloned()
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({"error":"task is not currently recommendable"})),
            )
        })?;
    if let Some(plan) = canary_plan.as_ref() {
        recommendation.canary = Some(plan.metadata.clone());
    }
    let decision_agent = match recommendation.agent_ref.as_deref() {
        Some(agent_ref) => Some(
            resolve_active_agent_tx(&mut tx, company_id, agent_ref)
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
    // D1b (hsm-self-resolving-principal-admission-zwzy): the context runs on
    // THIS transaction instead of grabbing a second pooled connection
    // mid-handler — the amplification that starved bounded pools and blocked
    // this route's handler-owned migration.
    let context = super::flywheel_context::build_selector_context(
        &mut tx,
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
        serde_json::to_value(&context).unwrap_or_else(|_| json!({"error":"serialization_failed"})),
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
    let mut governance = governance_context_tx(
        &mut tx,
        company_id,
        &actor,
        SCOPE_TASKS,
        Some(&receipt_auth),
    )
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    if let Some(governance) = governance.as_object_mut() {
        governance.insert(
            "authenticated_principal_kind".to_string(),
            json!(author.principal_kind),
        );
        governance.insert(
            "authenticated_principal_id".to_string(),
            json!(author.principal_id),
        );
    }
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
        .bind(SqlxJson(with_governance(
            json!({
                "schema":"hsm.flywheel.selection_refusal.v1",
                "task_id":recommendation.task_id,
                "agent_ref":recommendation.agent_ref,
                "reason":reason,
            }),
            &governance,
        )))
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
           (company_id,task_id,agent_ref,company_agent_id,requested_agent_ref,idempotency_key,
            selector_version,score,score_components,required_skills,matched_skills,
            capability_fit,recommendation,created_by,receipt_id,author_principal_kind,
            author_principal_id,author_principal_token_id)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(recommendation.task_id)
    .bind(&recommendation.agent_ref)
    .bind(decision_agent.as_ref().map(|agent| agent.id))
    .bind(requested_agent)
    .bind(idempotency_key)
    .bind(recommendation.selector_version)
    .bind(recommendation.score)
    .bind(SqlxJson(
        serde_json::to_value(&recommendation.score_components).unwrap_or_else(|_| json!([])),
    ))
    .bind(SqlxJson(json!(recommendation.required_skills)))
    .bind(SqlxJson(json!(recommendation.matched_skills)))
    .bind(&recommendation.capability_fit)
    .bind(SqlxJson(
        serde_json::to_value(&recommendation).unwrap_or_else(|_| json!({})),
    ))
    .bind(&actor)
    .bind(receipt_id)
    .bind(&author.principal_kind)
    .bind(author.principal_id)
    .bind(author.principal_token_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(selection_author_insert_error)?;
    super::flywheel_dynamics::persist_selection_slate_tx(
        &mut tx,
        company_id,
        decision_id,
        recommendation.task_id,
        &recommendations,
        eligible_candidate_count,
        &context.context_digest,
        canary_plan.map(|plan| (plan.assignment, plan.slate_context_digest)),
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
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let bead_id = body.bead_id.trim();
    let canonical_status = body.canonical_status.trim();
    let source_revision = body.source_revision.trim();
    let now = Utc::now();
    let evidence_bytes = serde_json::to_vec(&json!({
        "gate_summary": &body.gate_summary,
        "capacity_summary": &body.capacity_summary,
        "canonical_status": canonical_status,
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
        || !matches!(
            canonical_status,
            "open" | "in_progress" | "blocked" | "deferred" | "closed" | "tombstone"
        )
        || !valid_beads_source_revision(source_revision)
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
        canonical_status,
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
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_VALIDATION).await?;
    let executor =
        super::bead_outbox::authenticate_executor_tx(&mut tx, company_id, &headers).await?;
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
        "SELECT id,company_id,bead_id,task_id,canonical_status,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id,created_at FROM company_flywheel_bead_evidence WHERE company_id=$1 AND bead_id=$2 AND snapshot_digest=$3",
    )
    .bind(company_id).bind(bead_id).bind(&digest).fetch_optional(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))? {
        tx.commit().await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
        return Ok((StatusCode::OK, Json(json!({"evidence":existing,"created":false}))));
    }
    let recorded_by = executor.actor;
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,'authored_flywheel_bead_evidence_recorded','bead',$3,$4,'info','system') RETURNING id",
    )
    .bind(company_id).bind(&recorded_by).bind(bead_id)
    .bind(SqlxJson(json!({"schema":"hsm.flywheel.bead_evidence.v1","task_id":body.task_id,"canonical_status":canonical_status,"snapshot_digest":digest,"captured_at":body.captured_at,"expires_at":body.expires_at,"source_revision":source_revision})))
    .fetch_one(&mut *tx).await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
    let evidence = sqlx::query_as::<_, BeadEvidenceRow>(
        r#"INSERT INTO company_flywheel_bead_evidence(company_id,bead_id,task_id,canonical_status,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
           RETURNING id,company_id,bead_id,task_id,canonical_status,snapshot_digest,captured_at,expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id,created_at"#,
    )
    .bind(company_id).bind(bead_id).bind(body.task_id).bind(canonical_status).bind(&digest).bind(body.captured_at).bind(body.expires_at)
    .bind(SqlxJson(body.gate_summary)).bind(SqlxJson(body.capacity_summary)).bind(source_revision).bind(&recorded_by).bind(receipt_id)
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

async fn record_projection_reconciliation_event(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(mut body): Json<RecordProjectionReconciliationEventBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let event_type = body.event_type.trim();
    if body.summary.is_null() {
        body.summary = json!({});
    }
    let source_revision = body
        .source_revision
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let error_class = body
        .error_class
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let valid = matches!(event_type, "started" | "succeeded" | "failed")
        && body.summary.is_object()
        && serde_json::to_vec(&body.summary).is_ok_and(|bytes| bytes.len() <= 32 * 1024)
        && source_revision.is_none_or(|value| value.len() <= 512)
        && match event_type {
            "succeeded" => {
                source_revision.is_some_and(valid_beads_source_revision)
                    && body.summary["unresolvedProjectionDrift"].as_u64() == Some(0)
            }
            _ => true,
        }
        && match event_type {
            "failed" => error_class.is_some_and(|value| value.len() <= 128),
            _ => error_class.is_none(),
        };
    if !valid {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"bounded projection reconciliation event required"})),
        ));
    }

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin projection reconciliation event", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_VALIDATION).await?;
    let executor =
        super::bead_outbox::authenticate_executor_tx(&mut tx, company_id, &headers).await?;
    let inserted = sqlx::query_as::<_, ProjectionReconciliationEventRow>(
        r#"INSERT INTO company_beads_projection_reconciliation_events
           (company_id,reconciliation_id,event_type,source_revision,summary,error_class)
           VALUES($1,$2,$3,$4,$5,$6)
           ON CONFLICT(company_id,reconciliation_id,event_type) DO NOTHING
           RETURNING id,company_id,reconciliation_id,event_type,source_revision,summary,error_class,created_at"#,
    )
    .bind(company_id)
    .bind(body.reconciliation_id)
    .bind(event_type)
    .bind(source_revision)
    .bind(SqlxJson(body.summary.clone()))
    .bind(error_class)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("record projection reconciliation event", error))?;
    let (event, created) = if let Some(event) = inserted {
        (event, true)
    } else {
        let event = sqlx::query_as::<_, ProjectionReconciliationEventRow>(
            r#"SELECT id,company_id,reconciliation_id,event_type,source_revision,summary,error_class,created_at
               FROM company_beads_projection_reconciliation_events
               WHERE company_id=$1 AND reconciliation_id=$2 AND event_type=$3"#,
        )
        .bind(company_id)
        .bind(body.reconciliation_id)
        .bind(event_type)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("read projection reconciliation replay", error))?;
        if event.source_revision.as_deref() != source_revision
            || event.summary.0 != body.summary
            || event.error_class.as_deref() != error_class
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"reconciliation event replay payload mismatch"})),
            ));
        }
        (event, false)
    };
    let escalation = if created && event.event_type == "failed" {
        let (consecutive_failures, _) = projection_failure_streak_tx(&mut tx, company_id)
            .await
            .map_err(|error| db_err("read projection reconciliation failure streak", error))?;
        projection_failure_escalation(company_id, event.id, consecutive_failures)
    } else {
        None
    };
    if created {
        sqlx::query(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,$2,'beads_projection_reconciliation_event_recorded',
                        'beads_projection_reconciliation',$3,$4,'info','system')"#,
        )
        .bind(company_id)
        .bind(&executor.actor)
        .bind(body.reconciliation_id.to_string())
        .bind(SqlxJson(json!({
            "schema":"hsm.beads_projection_reconciliation_identity.v1",
            "event_id":event.id,
            "event_type":event.event_type,
            "source_revision":event.source_revision,
            "principal_token_id":executor.principal_token_id,
            "principal_id":executor.principal_id,
        })))
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("record projection reconciliation executor identity", error))?;
    }
    if let Some(envelope) = &escalation {
        sqlx::query(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,$2,'beads_projection_escalation',
                        'beads_projection_reconciliation',$3,$4,'warning','system')"#,
        )
        .bind(company_id)
        .bind(&executor.actor)
        .bind(body.reconciliation_id.to_string())
        .bind(SqlxJson(envelope.to_json()))
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("record projection reconciliation escalation", error))?;
    }
    tx.commit()
        .await
        .map_err(|error| db_err("commit projection reconciliation event", error))?;
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({
            "event":event,
            "created":created,
            "escalation":escalation.map(|envelope| envelope.to_json()),
        })),
    ))
}

/// Failure streak at which projection health raises `failure_alarm`. Low on
/// purpose: a projection that cannot reconcile five times in a row is broken
/// (lapsed credential, schema drift), not transiently unlucky.
pub(crate) const PROJECTION_CONSECUTIVE_FAILURE_ALARM: i64 = 5;

async fn projection_failure_streak_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<(i64, Option<chrono::DateTime<Utc>>), sqlx::Error> {
    sqlx::query_as(
        r#"SELECT count(*), min(created_at)
           FROM company_beads_projection_reconciliation_events
           WHERE company_id=$1
             AND event_type='failed'
             AND created_at > COALESCE(
                 (SELECT max(created_at)
                    FROM company_beads_projection_reconciliation_events
                   WHERE company_id=$1 AND event_type='succeeded'),
                 'epoch'::timestamptz)"#,
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

/// The projection failure-streak escalation, as one named seam so the
/// production path and its test raise the identical envelope (bead
/// hsm-doctrine-escalation-envelope-66ki).
///
/// The threshold is owned here, so the health projection, persistence path,
/// and tests cannot drift into three different alarm decisions.
pub(crate) fn projection_failure_escalation(
    company_id: Uuid,
    event_id: Uuid,
    consecutive_failures: i64,
) -> Option<company_os_core::escalation::EscalationEnvelope> {
    if consecutive_failures < PROJECTION_CONSECUTIVE_FAILURE_ALARM {
        return None;
    }
    company_os_core::escalation::EscalationEnvelope::new(
        company_os_core::escalation::EscalationSource::BeadsProjectionReconciliation,
        company_os_core::escalation::EscalationScope::Company,
        &company_id.to_string(),
        company_os_core::escalation::EscalationReason::ConsecutiveFailureStreak,
        Some(consecutive_failures.max(0) as u64),
        Some(PROJECTION_CONSECUTIVE_FAILURE_ALARM as u64),
        &format!("projection_reconciliation_event:{event_id}"),
        company_os_core::escalation::RequestedAuthority::Advise,
    )
    .ok()
}

async fn projection_reconciliation_health(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin projection reconciliation health read", error))?;
    let latest = sqlx::query_as::<_, ProjectionReconciliationEventRow>(
        r#"SELECT id,company_id,reconciliation_id,event_type,source_revision,summary,error_class,created_at
           FROM company_beads_projection_reconciliation_events
           WHERE company_id=$1
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("read projection reconciliation health", error))?;
    let last_success = sqlx::query_as::<_, ProjectionReconciliationEventRow>(
        r#"SELECT id,company_id,reconciliation_id,event_type,source_revision,summary,error_class,created_at
           FROM company_beads_projection_reconciliation_events
           WHERE company_id=$1
             AND event_type='succeeded'
             AND summary->'unresolvedProjectionDrift' = '0'::jsonb
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("read last successful projection reconciliation", error))?;
    // Consecutive failures since the last success, however partial. The
    // 2026-08 beads-projection incident failed 2,002 times in a row while
    // health reported only the latest event; the streak is the alarm signal.
    let (consecutive_failures, failing_since) = projection_failure_streak_tx(&mut tx, company_id)
        .await
        .map_err(|error| db_err("read projection reconciliation failure streak", error))?;
    let enrolled = super::bead_outbox::worker_is_enrolled_tx(&mut tx, company_id)
        .await
        .map_err(|error| db_err("read Beads worker enrollment", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit projection reconciliation health read", error))?;
    let now = Utc::now();
    let status = match latest.as_ref() {
        None => "never_run",
        Some(event) if event.event_type == "failed" => "failed",
        Some(event)
            if event.event_type == "started"
                && now.signed_duration_since(event.created_at) > chrono::Duration::minutes(10) =>
        {
            "stalled"
        }
        Some(event) if event.event_type == "started" => "running",
        Some(event)
            if event.event_type == "succeeded"
                && event.summary.0["unresolvedProjectionDrift"].as_u64() != Some(0) =>
        {
            "drifted"
        }
        Some(event)
            if now.signed_duration_since(event.created_at) > chrono::Duration::minutes(10) =>
        {
            "stale"
        }
        Some(_) => "healthy",
    };
    // A sync that has gone quiet because no worker may sign in will not recover
    // by itself, and a refused worker cannot report that: say it here.
    let status = if !enrolled && matches!(status, "never_run" | "stalled" | "stale") {
        "enrollment_required"
    } else {
        status
    };
    let escalation = latest.as_ref().and_then(|event| {
        projection_failure_escalation(company_id, event.id, consecutive_failures)
    });
    let failure_alarm = escalation.is_some();
    // The alarm now speaks the shared escalation vocabulary instead of a
    // shape private to this endpoint; `failure_alarm` stays for existing
    // consumers.
    Ok(Json(json!({
        "schema":"hsm.beads_projection.health.v1",
        "company_id":company_id,
        "status":status,
        "healthy":status == "healthy",
        "latest_event":latest,
        "last_success":last_success,
        "consecutive_failures":consecutive_failures,
        "failing_since":failing_since,
        "failure_alarm":failure_alarm,
        "escalation":escalation.map(|envelope| envelope.to_json()),
    })))
}

pub(crate) fn claim_preparation_error(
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

pub(crate) async fn finish_claim_preparation(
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
            // Forbidden refusals also carry a receipt now
            // (hsm-refusal-receipts-g3ki) and are raised strictly before any
            // outbox mutation, so committing persists only the receipt.
            let has_refusal_receipt = matches!(
                error,
                super::claim_preparation::ClaimPreparationError::Conflict {
                    reason: Some(_),
                    ..
                } | super::claim_preparation::ClaimPreparationError::Forbidden(_)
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
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_VALIDATION).await?;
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
            principal_token: Some(&authenticated.principal_token),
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
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_VALIDATION).await?;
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
            principal_token: Some(&authenticated.principal_token),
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
            "/api/company/companies/:company_id/flywheel/projection-reconciliation-events",
            post(record_projection_reconciliation_event),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/projection-health",
            get(projection_reconciliation_health),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/selection-decisions/:decision_id/prepare-claim",
            post(prepare_selected_claim_shared),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/claim-offers",
            post(prepare_claim_offer),
        )
        .merge(canary::router())
        .merge(choice_classes::router())
        .merge(promotion::router())
}

#[cfg(test)]
#[path = "flywheel_selector/slate_integrity_tests.rs"]
mod slate_integrity_tests;

#[cfg(test)]
#[path = "flywheel_selector/canary_tests.rs"]
mod canary_tests;

#[cfg(test)]
#[path = "flywheel_selector/promotion_tests.rs"]
mod promotion_tests;

#[cfg(test)]
#[path = "flywheel_selector/claim_preparation_tests.rs"]
mod claim_preparation_tests;

#[cfg(test)]
#[path = "flywheel_selector/decision_identity_tests.rs"]
mod decision_identity_tests;

#[cfg(test)]
pub(crate) mod tests;
