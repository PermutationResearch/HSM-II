//! Unified operator admission read model and governed capacity-policy setup.
//!
//! Flywheel recommendations remain advisory and task admission remains owned by
//! `company-os-core`. This module joins the existing task, Bead, selection,
//! outbox, run, policy, and receipt evidence into one operator-facing decision
//! contract. Policy preview is read-only; confirmation is an authenticated,
//! owner/admin-only transaction with a governance receipt.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Row};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::flywheel_selector::{rank_ready_tasks, FlywheelRecommendation};
use super::work_package_governance::{
    governance_context_tx, resolve_admin_principal_tx, with_governance, SCOPE_POLICY,
};
use super::{no_db, verify_company};

type ApiError = (StatusCode, Json<Value>);

const CONTRACT_SCHEMA: &str = "company_os.admission_control.v1";
const POLICY_PREVIEW_SCHEMA: &str = "company_os.admission_policy_preview.v1";
const POLICY_RECEIPT_SCHEMA: &str = "company_os.admission_policy_receipt.v1";
const MAX_DECISIONS: i64 = 200;
const ADMISSION_TASK_SQL: &str = r#"SELECT t.id,t.title,t.state,t.priority,t.requires_human,t.owner_persona,t.checked_out_by,
                  bead.bead_id,
                  EXISTS(
                    SELECT 1 FROM task_dependencies dependency
                    JOIN tasks prerequisite ON prerequisite.company_id=dependency.company_id AND prerequisite.id=dependency.depends_on_task_id
                    WHERE dependency.company_id=t.company_id AND dependency.task_id=t.id
                      AND prerequisite.state NOT IN ('done','closed','cancelled')
                  ) AS dependency_blocked,
                  active_run.id AS active_run_id,
                  active_run.status AS active_run_status,
                  outbox.status AS outbox_status,
                  outbox.receipt_id AS outbox_receipt_id,
                  selection.id AS selection_decision_id,
                  selection.receipt_id AS selection_receipt_id
           FROM tasks t
           LEFT JOIN LATERAL (
             SELECT correlation.bead_id FROM bead_task_correlations correlation
             WHERE correlation.company_id=t.company_id AND correlation.task_id=t.id AND correlation.phase='linked'
             ORDER BY correlation.created_at DESC,correlation.id DESC LIMIT 1
           ) bead ON true
           LEFT JOIN LATERAL (
             SELECT run.id,run.status FROM agent_runs run
             WHERE run.company_id=t.company_id AND run.task_id=t.id AND run.status='running'
             ORDER BY run.started_at DESC,run.id DESC LIMIT 1
           ) active_run ON true
           LEFT JOIN LATERAL (
             SELECT operation.status,operation.receipt_id FROM company_bead_outbox_operations operation
             WHERE operation.company_id=t.company_id AND operation.task_id=t.id
             ORDER BY operation.created_at DESC,operation.id DESC LIMIT 1
           ) outbox ON true
           LEFT JOIN LATERAL (
             SELECT decision.id,decision.receipt_id FROM company_flywheel_selection_decisions decision
             WHERE decision.company_id=t.company_id AND decision.task_id=t.id
             ORDER BY decision.created_at DESC,decision.id DESC LIMIT 1
           ) selection ON true
           WHERE t.company_id=$1 AND t.state NOT IN ('done','closed','cancelled')
             AND (NOT $3::boolean OR bead.bead_id IS NOT NULL)
           ORDER BY t.priority DESC,t.created_at ASC LIMIT $2"#;

#[derive(Debug, Deserialize)]
struct AdmissionQuery {
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default = "default_limit")]
    limit: i64,
    #[serde(default)]
    linked_beads_only: bool,
}

fn default_limit() -> i64 {
    100
}

#[derive(Clone, Debug, Deserialize)]
struct PolicyBody {
    agent_ref: String,
    autonomy_enabled: bool,
    #[serde(default)]
    kill_switch: bool,
    max_concurrent_runs: i32,
    daily_budget_cents: i64,
    agent_monthly_budget_cents: i64,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Clone, Debug)]
struct PolicySnapshot {
    configured: bool,
    autonomy_enabled: bool,
    kill_switch: bool,
    max_concurrent_runs: Option<i32>,
    daily_budget_cents: Option<i64>,
    active_company_runs: i64,
    daily_spend_cents: i64,
    agent_ref: String,
    agent_exists: bool,
    agent_monthly_budget_cents: Option<i64>,
    agent_monthly_spend_cents: i64,
    updated_by: Option<String>,
    updated_at: Option<String>,
}

impl PolicySnapshot {
    fn as_json(&self) -> Value {
        json!({
            "configured": self.configured,
            "autonomyEnabled": self.autonomy_enabled,
            "killSwitch": self.kill_switch,
            "maxConcurrentRuns": self.max_concurrent_runs,
            "dailyBudgetCents": self.daily_budget_cents,
            "activeCompanyRuns": self.active_company_runs,
            "dailySpendCents": self.daily_spend_cents,
            "agentRef": self.agent_ref,
            "agentExists": self.agent_exists,
            "agentMonthlyBudgetCents": self.agent_monthly_budget_cents,
            "agentMonthlySpendCents": self.agent_monthly_spend_cents,
            "updatedBy": self.updated_by,
            "updatedAt": self.updated_at,
        })
    }

    fn blocking_reason(&self) -> Option<&'static str> {
        if !self.configured {
            return Some("capacity_policy_missing");
        }
        if !self.autonomy_enabled {
            return Some("autonomy_disabled");
        }
        if self.kill_switch {
            return Some("kill_switch_active");
        }
        if self
            .max_concurrent_runs
            .is_some_and(|limit| self.active_company_runs >= i64::from(limit))
        {
            return Some("company_capacity_exhausted");
        }
        if self
            .daily_budget_cents
            .is_some_and(|limit| self.daily_spend_cents >= limit)
        {
            return Some("company_daily_budget_exhausted");
        }
        if self
            .agent_monthly_budget_cents
            .is_some_and(|limit| self.agent_monthly_spend_cents >= limit)
        {
            return Some("agent_monthly_budget_exhausted");
        }
        None
    }

    fn executable_slots(&self) -> i64 {
        if self.blocking_reason().is_some() {
            return 0;
        }
        self.max_concurrent_runs
            .map(|limit| (i64::from(limit) - self.active_company_runs).max(0))
            .unwrap_or(0)
    }
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error.to_string() })),
    )
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn validate_policy(body: &PolicyBody) -> Result<(), ApiError> {
    let agent_ref = body.agent_ref.trim();
    if agent_ref.is_empty() || agent_ref.len() > 128 {
        return Err(bad_request("agent_ref must contain 1 to 128 characters"));
    }
    if !(1..=64).contains(&body.max_concurrent_runs) {
        return Err(bad_request("max_concurrent_runs must be between 1 and 64"));
    }
    if !(1..=100_000_000).contains(&body.daily_budget_cents) {
        return Err(bad_request(
            "daily_budget_cents must be between 1 and 100000000",
        ));
    }
    if !(1..=1_000_000_000).contains(&body.agent_monthly_budget_cents) {
        return Err(bad_request(
            "agent_monthly_budget_cents must be between 1 and 1000000000",
        ));
    }
    Ok(())
}

async fn load_policy_snapshot(
    pool: &PgPool,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<PolicySnapshot, sqlx::Error> {
    let policy = sqlx::query(
        r#"SELECT autonomy_enabled,kill_switch,max_concurrent_runs,
                  CASE WHEN daily_budget_usd > 0 THEN round(daily_budget_usd*100)::bigint END AS daily_budget_cents,
                  updated_by,updated_at::text AS updated_at
           FROM company_autonomy_policies WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    let active_company_runs: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agent_runs WHERE company_id=$1 AND status='running'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let daily_spend_cents: i64 = sqlx::query_scalar(
        "SELECT COALESCE(round(sum(amount)*100),0)::bigint FROM spend_events WHERE company_id=$1 AND created_at >= date_trunc('day',now())",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    let agent = sqlx::query(
        r#"SELECT budget_monthly_cents::bigint AS budget_monthly_cents
           FROM company_agents
           WHERE company_id=$1 AND lower(name)=lower($2) AND status='active'"#,
    )
    .bind(company_id)
    .bind(agent_ref)
    .fetch_optional(pool)
    .await?;
    let agent_monthly_spend_cents: i64 = sqlx::query_scalar(
        "SELECT COALESCE(round(sum(amount)*100),0)::bigint FROM spend_events WHERE company_id=$1 AND lower(agent_ref)=lower($2) AND created_at >= date_trunc('month',now())",
    )
    .bind(company_id)
    .bind(agent_ref)
    .fetch_one(pool)
    .await?;

    Ok(PolicySnapshot {
        configured: policy.is_some(),
        autonomy_enabled: policy
            .as_ref()
            .map(|row| row.get("autonomy_enabled"))
            .unwrap_or(false),
        kill_switch: policy
            .as_ref()
            .map(|row| row.get("kill_switch"))
            .unwrap_or(false),
        max_concurrent_runs: policy.as_ref().map(|row| row.get("max_concurrent_runs")),
        daily_budget_cents: policy
            .as_ref()
            .and_then(|row| row.get("daily_budget_cents")),
        active_company_runs,
        daily_spend_cents,
        agent_ref: agent_ref.to_string(),
        agent_exists: agent.is_some(),
        agent_monthly_budget_cents: agent
            .as_ref()
            .and_then(|row| row.get("budget_monthly_cents")),
        agent_monthly_spend_cents,
        updated_by: policy.as_ref().and_then(|row| row.get("updated_by")),
        updated_at: policy.as_ref().and_then(|row| row.get("updated_at")),
    })
}

fn evidence_allows_claim(recommendation: &FlywheelRecommendation) -> bool {
    if recommendation.bead_evidence.status != "current" {
        return false;
    }
    let Some(gates) = recommendation.bead_evidence.gate_summary.as_ref() else {
        return false;
    };
    gates.get("all_required_passed").and_then(Value::as_bool) == Some(true)
        && gates.get("critical").and_then(Value::as_i64) == Some(0)
}

fn policy_preview(
    before: &PolicySnapshot,
    proposed: &PolicyBody,
    recommendations: &[FlywheelRecommendation],
) -> Value {
    let claimable: Vec<&FlywheelRecommendation> = recommendations
        .iter()
        .filter(|recommendation| evidence_allows_claim(recommendation))
        .collect();
    let proposed_blocker = if !proposed.autonomy_enabled {
        Some("autonomy_disabled")
    } else if proposed.kill_switch {
        Some("kill_switch_active")
    } else if before.active_company_runs >= i64::from(proposed.max_concurrent_runs) {
        Some("company_capacity_exhausted")
    } else if before.daily_spend_cents >= proposed.daily_budget_cents {
        Some("company_daily_budget_exhausted")
    } else if before.agent_monthly_spend_cents >= proposed.agent_monthly_budget_cents {
        Some("agent_monthly_budget_exhausted")
    } else {
        None
    };
    let after_slots = if proposed_blocker.is_some() {
        0
    } else {
        (i64::from(proposed.max_concurrent_runs) - before.active_company_runs).max(0)
    };
    let before_executable = before.executable_slots().min(claimable.len() as i64);
    let after_executable = after_slots.min(claimable.len() as i64);
    json!({
        "schema": POLICY_PREVIEW_SCHEMA,
        "advisoryOnly": true,
        "recommendationsEvaluated": recommendations.len(),
        "receiptAndGateReady": claimable.len(),
        "before": {
            "executableNow": before_executable,
            "blockingReason": before.blocking_reason(),
        },
        "after": {
            "executableNow": after_executable,
            "availableRunSlots": after_slots,
            "blockingReason": proposed_blocker,
            "taskIds": claimable.iter().take(after_executable as usize).map(|item| item.task_id).collect::<Vec<_>>(),
        },
        "stillBlocked": recommendations.len().saturating_sub(after_executable as usize),
        "note": "Preview only. Company OS rechecks live dependencies, evidence, gates, capacity, budgets, and authority at handoff.",
    })
}

fn next_action(state: &str, reason: &str) -> Value {
    match state {
        "ready" => json!({"kind":"prepare_claim","label":"Prepare governed claim"}),
        "needs_setup" if reason == "capacity_policy_missing" => {
            json!({"kind":"configure_policy","label":"Configure capacity and budgets"})
        }
        "needs_setup" if reason == "bead_evidence_not_current" => {
            json!({"kind":"refresh_evidence","label":"Refresh BR/BV evidence"})
        }
        "needs_human" => json!({"kind":"review","label":"Review required decision"}),
        "running" => json!({"kind":"inspect_run","label":"Inspect active run"}),
        "reconcile" => json!({"kind":"reconcile","label":"Reconcile receipt outcome"}),
        _ => json!({"kind":"inspect","label":"Inspect blockers"}),
    }
}

async fn admission_control(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<AdmissionQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let agent_ref = query
        .agent_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("codex");
    let policy = load_policy_snapshot(pool, company_id, agent_ref)
        .await
        .map_err(internal)?;
    let recommendations = rank_ready_tasks(pool, company_id, Some(agent_ref), 50)
        .await
        .map_err(internal)?;
    let recommendation_by_task: HashMap<Uuid, &FlywheelRecommendation> = recommendations
        .iter()
        .map(|recommendation| (recommendation.task_id, recommendation))
        .collect();

    let rows = sqlx::query(ADMISSION_TASK_SQL)
        .bind(company_id)
        .bind(query.limit.clamp(1, MAX_DECISIONS))
        .bind(query.linked_beads_only)
        .fetch_all(pool)
        .await
        .map_err(internal)?;

    let mut counts = BTreeMap::from([
        ("ready", 0_i64),
        ("needs_setup", 0_i64),
        ("running", 0_i64),
        ("needs_human", 0_i64),
        ("blocked", 0_i64),
        ("reconcile", 0_i64),
    ]);
    let mut decisions = Vec::with_capacity(rows.len());
    let policy_blocker = policy.blocking_reason();
    for row in rows {
        let task_id: Uuid = row.get("id");
        let task_state: String = row.get("state");
        let requires_human: bool = row.get("requires_human");
        let dependency_blocked: bool = row.get("dependency_blocked");
        let active_run_id: Option<Uuid> = row.get("active_run_id");
        let outbox_status: Option<String> = row.get("outbox_status");
        let recommendation = recommendation_by_task.get(&task_id).copied();
        let (state, reason) = if outbox_status.as_deref() == Some("reconciliation_required") {
            ("reconcile", "receipt_outcome_ambiguous")
        } else if active_run_id.is_some() || task_state == "in_progress" {
            ("running", "run_active")
        } else if requires_human {
            ("needs_human", "human_approval_required")
        } else if dependency_blocked {
            ("blocked", "dependency_blocked")
        } else if let Some(recommendation) = recommendation {
            if recommendation.bead_evidence.status != "current" {
                ("needs_setup", "bead_evidence_not_current")
            } else if !evidence_allows_claim(recommendation) {
                ("blocked", "gates_not_passing")
            } else if let Some(reason) = policy_blocker {
                let state = if matches!(reason, "capacity_policy_missing" | "autonomy_disabled") {
                    "needs_setup"
                } else {
                    "blocked"
                };
                (state, reason)
            } else {
                ("ready", "admission_checks_current")
            }
        } else {
            ("blocked", "not_currently_recommended")
        };
        *counts.entry(state).or_default() += 1;
        decisions.push(json!({
            "taskId": task_id,
            "beadId": row.get::<Option<String>, _>("bead_id"),
            "title": row.get::<String, _>("title"),
            "priority": row.get::<i32, _>("priority"),
            "taskState": task_state,
            "agentRef": recommendation.and_then(|item| item.agent_ref.clone()).or_else(|| row.get::<Option<String>, _>("checked_out_by")).or_else(|| row.get::<Option<String>, _>("owner_persona")),
            "state": state,
            "primaryReasonCode": reason,
            "nextAction": next_action(state, reason),
            "recommendation": recommendation.map(|item| json!({
                "score": item.score,
                "capabilityFit": item.capability_fit,
                "requiredSkills": item.required_skills,
                "matchedSkills": item.matched_skills,
                "evidenceStatus": item.bead_evidence.status,
                "evaluatedAt": item.evaluated_at,
            })),
            "identity": {
                "taskId": task_id,
                "beadId": row.get::<Option<String>, _>("bead_id"),
                "selectionDecisionId": row.get::<Option<Uuid>, _>("selection_decision_id"),
                "runId": active_run_id,
                "receiptId": row.get::<Option<Uuid>, _>("outbox_receipt_id").or_else(|| row.get::<Option<Uuid>, _>("selection_receipt_id")),
            },
            "execution": {
                "runStatus": row.get::<Option<String>, _>("active_run_status"),
                "outboxStatus": outbox_status,
            },
        }));
    }

    Ok(Json(json!({
        "schema": CONTRACT_SCHEMA,
        "companyId": company_id,
        "generatedAt": chrono::Utc::now(),
        "agentRef": agent_ref,
        "scope": if query.linked_beads_only { "linked_beads" } else { "company" },
        "authority": "Company OS task admission and receipt ledger",
        "policy": policy.as_json(),
        "summary": {
            "total": decisions.len(),
            "executableNow": counts.get("ready").copied().unwrap_or(0),
            "counts": counts,
        },
        "decisions": decisions,
    })))
}

async fn preview_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<PolicyBody>,
) -> Result<Json<Value>, ApiError> {
    validate_policy(&body)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let before = load_policy_snapshot(pool, company_id, body.agent_ref.trim())
        .await
        .map_err(internal)?;
    if !before.agent_exists {
        return Err(bad_request(
            "agent_ref must identify an active company agent",
        ));
    }
    let recommendations = rank_ready_tasks(pool, company_id, Some(body.agent_ref.trim()), 50)
        .await
        .map_err(internal)?;
    Ok(Json(policy_preview(&before, &body, &recommendations)))
}

async fn confirm_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PolicyBody>,
) -> Result<Json<Value>, ApiError> {
    validate_policy(&body)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let before = load_policy_snapshot(pool, company_id, body.agent_ref.trim())
        .await
        .map_err(internal)?;
    if !before.agent_exists {
        return Err(bad_request(
            "agent_ref must identify an active company agent",
        ));
    }
    let recommendations = rank_ready_tasks(pool, company_id, Some(body.agent_ref.trim()), 50)
        .await
        .map_err(internal)?;
    let impact = policy_preview(&before, &body, &recommendations);

    let mut tx = pool.begin().await.map_err(internal)?;
    let claimed_actor = body.actor.as_deref().unwrap_or("");
    let (actor, auth) =
        resolve_admin_principal_tx(&mut tx, company_id, &headers, claimed_actor, "operator")
            .await?;
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin'))",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({ "error": "only an active company owner or admin may change admission policy" }),
            ),
        ));
    }

    sqlx::query(
        r#"INSERT INTO company_autonomy_policies
             (company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd,updated_by,updated_at)
           VALUES($1,$2,$3,$4,$5::bigint/100.0,$6,now())
           ON CONFLICT(company_id) DO UPDATE SET
             autonomy_enabled=excluded.autonomy_enabled,
             kill_switch=excluded.kill_switch,
             max_concurrent_runs=excluded.max_concurrent_runs,
             daily_budget_usd=excluded.daily_budget_usd,
             updated_by=excluded.updated_by,
             updated_at=now()"#,
    )
    .bind(company_id)
    .bind(body.autonomy_enabled)
    .bind(body.kill_switch)
    .bind(body.max_concurrent_runs)
    .bind(body.daily_budget_cents)
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let updated_agents = sqlx::query(
        r#"UPDATE company_agents SET budget_monthly_cents=$3,updated_at=now()
           WHERE company_id=$1 AND lower(name)=lower($2) AND status='active'"#,
    )
    .bind(company_id)
    .bind(body.agent_ref.trim())
    .bind(body.agent_monthly_budget_cents)
    .execute(&mut *tx)
    .await
    .map_err(internal)?
    .rows_affected();
    if updated_agents != 1 {
        return Err(bad_request(
            "agent_ref no longer identifies one active company agent",
        ));
    }

    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth.as_ref())
            .await
            .map_err(internal)?;
    let receipt_payload = with_governance(
        json!({
            "schema": POLICY_RECEIPT_SCHEMA,
            "agentRef": body.agent_ref.trim(),
            "before": before.as_json(),
            "confirmed": {
                "autonomyEnabled": body.autonomy_enabled,
                "killSwitch": body.kill_switch,
                "maxConcurrentRuns": body.max_concurrent_runs,
                "dailyBudgetCents": body.daily_budget_cents,
                "agentMonthlyBudgetCents": body.agent_monthly_budget_cents,
            },
            "impactPreview": impact,
        }),
        &governance,
    );
    let origin = if auth.is_some() { "system" } else { "external" };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'authored_admission_policy_configured','company',$1::text,$3,'info',$4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(SqlxJson(receipt_payload))
    .bind(origin)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    let policy = load_policy_snapshot(pool, company_id, body.agent_ref.trim())
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": POLICY_RECEIPT_SCHEMA,
        "receiptId": receipt_id,
        "policy": policy.as_json(),
        "impact": impact,
    })))
}

const LEASE_CONFLICT_SCHEMA: &str = "company_os.admission_lease_conflicts.v1";
const MAX_LEASE_ROWS: i64 = 100;

/// Operator projection of the broker-backed file-lease ground truth parallel
/// coding admission stands on (bead hsm-agent-flywheel-operator-rollout-bat):
/// which paths are exclusively held right now (and by whom), and which
/// acquisitions recently CONFLICTED. Read-only — chat/presence never grants
/// authority, and neither does this view; the leases themselves stay owned by
/// `agent_file_leases`.
async fn admission_lease_conflicts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let active = sqlx::query(
        "SELECT path, agent_id, mode, expires_at
           FROM company_os_agent_file_leases
          WHERE company_id = $1 AND released_at IS NULL AND expires_at > now()
            AND mode = 'exclusive'
          ORDER BY expires_at DESC
          LIMIT $2",
    )
    .bind(company_id)
    .bind(MAX_LEASE_ROWS)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    let conflicts = sqlx::query(
        "SELECT path, agent_id, detail, created_at
           FROM company_os_agent_file_lease_events
          WHERE company_id = $1 AND event = 'conflict'
            AND created_at > now() - interval '24 hours'
          ORDER BY created_at DESC
          LIMIT $2",
    )
    .bind(company_id)
    .bind(MAX_LEASE_ROWS)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    Ok(Json(json!({
        "schema": LEASE_CONFLICT_SCHEMA,
        "active_exclusive": active
            .iter()
            .map(|row| json!({
                "path": row.get::<String, _>("path"),
                "agent_id": row.get::<String, _>("agent_id"),
                "mode": row.get::<String, _>("mode"),
                "expires_at": row.get::<chrono::DateTime<chrono::Utc>, _>("expires_at"),
            }))
            .collect::<Vec<_>>(),
        "recent_conflicts": conflicts
            .iter()
            .map(|row| json!({
                "path": row.get::<String, _>("path"),
                "agent_id": row.get::<String, _>("agent_id"),
                "detail": row.get::<SqlxJson<Value>, _>("detail").0,
                "at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            }))
            .collect::<Vec<_>>(),
        // Truncation is explicit, never silent.
        "truncated": active.len() as i64 == MAX_LEASE_ROWS
            || conflicts.len() as i64 == MAX_LEASE_ROWS,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/admission-control",
            get(admission_control),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/policy/preview",
            post(preview_policy),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/policy/confirm",
            post(confirm_policy),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/lease-conflicts",
            get(admission_lease_conflicts),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> PolicyBody {
        PolicyBody {
            agent_ref: "codex".into(),
            autonomy_enabled: true,
            kill_switch: false,
            max_concurrent_runs: 2,
            daily_budget_cents: 2_500,
            agent_monthly_budget_cents: 25_000,
            actor: None,
        }
    }

    #[test]
    fn policy_validation_rejects_implicit_or_unbounded_values() {
        let mut invalid = body();
        invalid.max_concurrent_runs = 0;
        assert!(validate_policy(&invalid).is_err());
        invalid = body();
        invalid.daily_budget_cents = 0;
        assert!(validate_policy(&invalid).is_err());
        invalid = body();
        invalid.agent_monthly_budget_cents = 0;
        assert!(validate_policy(&invalid).is_err());
    }

    #[test]
    fn missing_policy_is_never_executable() {
        let snapshot = PolicySnapshot {
            configured: false,
            autonomy_enabled: false,
            kill_switch: false,
            max_concurrent_runs: None,
            daily_budget_cents: None,
            active_company_runs: 0,
            daily_spend_cents: 0,
            agent_ref: "codex".into(),
            agent_exists: true,
            agent_monthly_budget_cents: None,
            agent_monthly_spend_cents: 0,
            updated_by: None,
            updated_at: None,
        };
        assert_eq!(snapshot.blocking_reason(), Some("capacity_policy_missing"));
        assert_eq!(snapshot.executable_slots(), 0);
    }

    #[test]
    fn next_actions_are_operator_facing() {
        assert_eq!(
            next_action("ready", "admission_checks_current")["kind"],
            "prepare_claim"
        );
        assert_eq!(
            next_action("needs_setup", "capacity_policy_missing")["kind"],
            "configure_policy"
        );
        assert_eq!(
            next_action("reconcile", "receipt_outcome_ambiguous")["kind"],
            "reconcile"
        );
    }

    #[test]
    fn linked_beads_scope_excludes_uncorrelated_company_tasks_before_limit() {
        let query: AdmissionQuery = serde_json::from_value(json!({
            "linked_beads_only": true,
        }))
        .unwrap();
        assert!(query.linked_beads_only);
        assert!(ADMISSION_TASK_SQL.contains("(NOT $3::boolean OR bead.bead_id IS NOT NULL)"));
        assert!(
            ADMISSION_TASK_SQL.find("bead.bead_id IS NOT NULL").unwrap()
                < ADMISSION_TASK_SQL.find("LIMIT $2").unwrap()
        );
    }
}

#[cfg(test)]
mod lease_conflict_tests {
    use super::super::agent_file_leases::{acquire, AcquireOutcome, AcquireRequest, LeaseMode};
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Admission Co', '/tmp/admission', '{}')
               RETURNING id"#,
        )
        .bind(format!("admission-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn exclusive(pool: &PgPool, company_id: Uuid, agent: &str, path: &str) -> AcquireOutcome {
        acquire(
            pool,
            AcquireRequest {
                company_id,
                task_id: None,
                run_id: None,
                agent_id: agent,
                path,
                mode: LeaseMode::Exclusive,
                ttl_seconds: 600,
            },
        )
        .await
        .expect("acquire")
    }

    /// The projection's two queries against the real lease ledger: an active
    /// exclusive lease appears; a refused second acquisition appears as a
    /// recent conflict; a foreign tenant sees neither.
    #[sqlx::test(migrations = "./migrations")]
    async fn lease_ground_truth_projects_active_holds_and_conflicts_tenant_scoped(pool: PgPool) {
        let company_id = company(&pool).await;
        let other_company = company(&pool).await;
        assert!(matches!(
            exclusive(&pool, company_id, "coder-a", "src/hot.rs").await,
            AcquireOutcome::Acquired(_)
        ));
        // The second agent's exclusive attempt on the same path is the
        // documented conflict outcome, receipted by the lease ledger.
        assert!(matches!(
            exclusive(&pool, company_id, "coder-b", "src/hot.rs").await,
            AcquireOutcome::Conflict { .. }
        ));

        let active: Vec<(String, String)> = sqlx::query_as(
            "SELECT path, agent_id FROM company_os_agent_file_leases
              WHERE company_id = $1 AND released_at IS NULL AND expires_at > now()
                AND mode = 'exclusive'",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            active,
            vec![("src/hot.rs".to_owned(), "coder-a".to_owned())]
        );

        let conflicts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM company_os_agent_file_lease_events
              WHERE company_id = $1 AND event = 'conflict'
                AND created_at > now() - interval '24 hours'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            conflicts, 1,
            "the refused acquisition is a receipted conflict"
        );

        // Tenant isolation: the other company sees nothing.
        for query in [
            "SELECT COUNT(*) FROM company_os_agent_file_leases WHERE company_id = $1",
            "SELECT COUNT(*) FROM company_os_agent_file_lease_events WHERE company_id = $1",
        ] {
            let foreign: i64 = sqlx::query_scalar(query)
                .bind(other_company)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(foreign, 0);
        }
    }
}
