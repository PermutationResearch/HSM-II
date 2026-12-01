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
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
#[cfg(test)]
use std::collections::HashSet;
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
// Keep the admission page within flywheel_selector's private 50-item output
// cap. This bounds the visible window but does not guarantee every admission
// row is among the score-ranked recommendations because the two paths order
// candidates differently; see the b030 cross-file follow-up to rank page IDs.
const MAX_DECISIONS: i64 = 50;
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
    MAX_DECISIONS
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
    /// Operating rule "split staffing": live task leases one agent may hold.
    /// Omitted keeps the stored value (default 1).
    #[serde(default)]
    max_active_tasks_per_agent: Option<i32>,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Clone, Debug)]
struct PolicySnapshot {
    configured: bool,
    autonomy_enabled: bool,
    kill_switch: bool,
    max_concurrent_runs: Option<i32>,
    max_active_tasks_per_agent: Option<i32>,
    daily_budget_cents: Option<i64>,
    active_company_runs: i64,
    daily_spend_cents: i64,
    agent_id: Option<Uuid>,
    agent_ref: String,
    agent_exists: bool,
    agent_monthly_budget_cents: Option<i64>,
    agent_monthly_spend_cents: i64,
    unresolved_agent_spend_events: i64,
    unresolved_agent_spend_cents: i64,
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
            "maxActiveTasksPerAgent": self.max_active_tasks_per_agent,
            "dailyBudgetCents": self.daily_budget_cents,
            "activeCompanyRuns": self.active_company_runs,
            "dailySpendCents": self.daily_spend_cents,
            "companyAgentId": self.agent_id,
            "agentRef": self.agent_ref,
            "agentExists": self.agent_exists,
            "agentMonthlyBudgetCents": self.agent_monthly_budget_cents,
            "agentMonthlySpendCents": self.agent_monthly_spend_cents,
            "unresolvedAgentSpendEvents": self.unresolved_agent_spend_events,
            "unresolvedAgentSpendCents": self.unresolved_agent_spend_cents,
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
        if self.agent_monthly_budget_cents.is_some() && self.unresolved_agent_spend_events > 0 {
            return Some("agent_spend_identity_unresolved");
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
    if body
        .max_active_tasks_per_agent
        .is_some_and(|limit| !(1..=64).contains(&limit))
    {
        return Err(bad_request(
            "max_active_tasks_per_agent must be between 1 and 64",
        ));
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
        r#"SELECT autonomy_enabled,kill_switch,max_concurrent_runs,max_active_tasks_per_agent,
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
    let agent =
        super::spend_identity::resolve_active_spend_agent(pool, company_id, agent_ref).await?;
    let agent_spend = match agent.as_ref() {
        Some(agent) => {
            super::spend_identity::monthly_agent_spend(pool, company_id, agent.id).await?
        }
        None => super::spend_identity::MonthlyAgentSpend::default(),
    };
    // NULL or non-positive budgets inherit the company/platform default, so a
    // claim is never admitted against an uncapped agent.
    let agent_cap = match agent.as_ref() {
        Some(agent) => Some(
            super::spend_identity::effective_agent_monthly_cap_cents(pool, company_id, agent)
                .await?,
        ),
        None => None,
    };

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
        max_active_tasks_per_agent: policy
            .as_ref()
            .map(|row| row.get("max_active_tasks_per_agent")),
        daily_budget_cents: policy
            .as_ref()
            .and_then(|row| row.get("daily_budget_cents")),
        active_company_runs,
        daily_spend_cents,
        agent_id: agent.as_ref().map(|agent| agent.id),
        agent_ref: agent
            .as_ref()
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| agent_ref.to_string()),
        agent_exists: agent.is_some(),
        agent_monthly_budget_cents: agent_cap.map(|cap| cap.cents),
        agent_monthly_spend_cents: agent_spend.spend_cents,
        unresolved_agent_spend_events: agent_spend.unresolved_events,
        unresolved_agent_spend_cents: agent_spend.unresolved_cents,
        updated_by: policy.as_ref().and_then(|row| row.get("updated_by")),
        updated_at: policy.as_ref().and_then(|row| row.get("updated_at")),
    })
}

/// Transaction-local twin of [`load_policy_snapshot`]. Callers that mutate
/// policy must read the pre-mutation snapshot through this one, after taking
/// the authority lock, so a concurrent confirmation cannot record a "before"
/// that predates another confirmation's already-committed change.
async fn load_policy_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_ref: &str,
) -> Result<PolicySnapshot, sqlx::Error> {
    let policy = sqlx::query(
        r#"SELECT autonomy_enabled,kill_switch,max_concurrent_runs,max_active_tasks_per_agent,
                  CASE WHEN daily_budget_usd > 0 THEN round(daily_budget_usd*100)::bigint END AS daily_budget_cents,
                  updated_by,updated_at::text AS updated_at
           FROM company_autonomy_policies WHERE company_id=$1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let active_company_runs: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agent_runs WHERE company_id=$1 AND status='running'",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let daily_spend_cents: i64 = sqlx::query_scalar(
        "SELECT COALESCE(round(sum(amount)*100),0)::bigint FROM spend_events WHERE company_id=$1 AND created_at >= date_trunc('day',now())",
    )
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let agent =
        super::spend_identity::resolve_active_spend_agent_tx(tx, company_id, agent_ref).await?;
    let agent_spend = match agent.as_ref() {
        Some(agent) => {
            super::spend_identity::monthly_agent_spend_tx(tx, company_id, agent.id).await?
        }
        None => super::spend_identity::MonthlyAgentSpend::default(),
    };
    // Same effective-cap rule as `load_policy_snapshot`: NULL or non-positive
    // budgets inherit the company/platform default.
    let agent_cap = match agent.as_ref() {
        Some(agent) => Some(
            super::spend_identity::effective_agent_monthly_cap_cents_tx(tx, company_id, agent)
                .await?,
        ),
        None => None,
    };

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
        max_active_tasks_per_agent: policy
            .as_ref()
            .map(|row| row.get("max_active_tasks_per_agent")),
        daily_budget_cents: policy
            .as_ref()
            .and_then(|row| row.get("daily_budget_cents")),
        active_company_runs,
        daily_spend_cents,
        agent_id: agent.as_ref().map(|agent| agent.id),
        agent_ref: agent
            .as_ref()
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| agent_ref.to_string()),
        agent_exists: agent.is_some(),
        agent_monthly_budget_cents: agent_cap.map(|cap| cap.cents),
        agent_monthly_spend_cents: agent_spend.spend_cents,
        unresolved_agent_spend_events: agent_spend.unresolved_events,
        unresolved_agent_spend_cents: agent_spend.unresolved_cents,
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
    } else if before.unresolved_agent_spend_events > 0 {
        Some("agent_spend_identity_unresolved")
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
        "needs_setup" if reason == "capacity_policy_missing" || reason == "autonomy_disabled" => {
            json!({"kind":"configure_policy","label":"Configure capacity and budgets"})
        }
        "needs_setup" if reason == "bead_evidence_not_current" => {
            json!({"kind":"refresh_evidence","label":"Refresh BR/BV evidence"})
        }
        "needs_human" => json!({"kind":"review","label":"Review required decision"}),
        "held" => json!({"kind":"review_override","label":"Review operator hold"}),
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
    // Omitted agent_ref means "no agent scope", not a specific identity.
    // Forcing an unresolvable literal default here used to make
    // rank_ready_tasks return zero recommendations for any company without
    // that exact agent, reading every open task as blocked/not_currently_recommended.
    let agent_ref = query
        .agent_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let policy = load_policy_snapshot(pool, company_id, agent_ref.unwrap_or(""))
        .await
        .map_err(internal)?;
    let recommendations = rank_ready_tasks(pool, company_id, agent_ref, MAX_DECISIONS)
        .await
        .map_err(internal)?;
    let recommendation_by_task: HashMap<Uuid, &FlywheelRecommendation> = recommendations
        .iter()
        .map(|recommendation| (recommendation.task_id, recommendation))
        .collect();
    // Operator overrides in force right now. A hold withholds a candidate from
    // admission and shows the operator who did it and why, with the receipt.
    let overrides = effective_override_rows(pool, company_id)
        .await
        .map_err(internal)?;
    let override_by_task: HashMap<Uuid, &Value> = overrides
        .iter()
        .filter_map(|entry| {
            entry["task_id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .map(|id| (id, entry))
        })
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
        ("held", 0_i64),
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
        let operator_override = override_by_task.get(&task_id).copied();
        let held = operator_override.is_some_and(|entry| entry["action"] == "hold");
        let (state, reason) = if outbox_status.as_deref() == Some("reconciliation_required") {
            ("reconcile", "receipt_outcome_ambiguous")
        } else if active_run_id.is_some() || task_state == "in_progress" {
            ("running", "run_active")
        } else if held {
            // Reported ahead of the advisory blockers: the hold is the reason an
            // operator controls and can release or roll back.
            ("held", "operator_override_hold")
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
            // Present whenever an operator override is in force, so a held
            // candidate carries its actor, reason, and receipt on the same row.
            "override": operator_override,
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
            // Bounded by remaining run slots, matching policy_preview's
            // before/after executableNow instead of the raw "ready" count.
            "executableNow": counts.get("ready").copied().unwrap_or(0).min(policy.executable_slots()),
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
    // Ranking uses the pool directly. Do it before opening the transaction so
    // a one-connection pool cannot wait on a connection already held below by
    // the authority-locked mutation transaction.
    let recommendations =
        rank_ready_tasks(pool, company_id, Some(body.agent_ref.trim()), MAX_DECISIONS)
            .await
            .map_err(internal)?;

    let mut tx = pool.begin().await.map_err(internal)?;
    let claimed_actor = body.actor.as_deref().unwrap_or("");
    // zwzy D1 (admin-only class): canonical authority lock inside the handler's
    // own transaction, before the admin revalidation.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    // This check used to be inlined here, a verbatim second copy of
    // `require_company_admin`'s body. Calling the shared helper makes the
    // authority model verifiable by the inventory's admin-only class instead of
    // invisible to it, and removes the duplicate SQL.
    let (actor, auth) = require_company_admin(
        &mut tx,
        company_id,
        &headers,
        claimed_actor,
        "only an active company owner or admin may change admission policy",
    )
    .await?;
    // Read the pre-mutation snapshot only after the authority lock, so a
    // concurrent confirmation for this company cannot both read the same
    // "before" and misstate what this write actually replaced in its receipt.
    let before = load_policy_snapshot_tx(&mut tx, company_id, body.agent_ref.trim())
        .await
        .map_err(internal)?;
    if !before.agent_exists {
        return Err(bad_request(
            "agent_ref must identify an active company agent",
        ));
    }
    let impact = policy_preview(&before, &body, &recommendations);

    sqlx::query(
        r#"INSERT INTO company_autonomy_policies
             (company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd,updated_by,updated_at,
              max_active_tasks_per_agent)
           VALUES($1,$2,$3,$4,$5::bigint/100.0,$6,now(),COALESCE($7,1))
           ON CONFLICT(company_id) DO UPDATE SET
             autonomy_enabled=excluded.autonomy_enabled,
             kill_switch=excluded.kill_switch,
             max_concurrent_runs=excluded.max_concurrent_runs,
             max_active_tasks_per_agent=COALESCE(
               $7,company_autonomy_policies.max_active_tasks_per_agent),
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
    .bind(body.max_active_tasks_per_agent)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(agent_id) = before.agent_id else {
        return Err(bad_request(
            "agent_ref no longer identifies one active company agent",
        ));
    };
    let updated_agents = sqlx::query(
        r#"UPDATE company_agents SET budget_monthly_cents=$3,updated_at=now()
           WHERE company_id=$1 AND id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(agent_id)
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

    // The kill switch stops live work, not only new admissions: every live
    // run of the company (every lane, including operator chat) and its
    // descendants gets a durable cancel request in this transaction.
    let cancelled_run_ids = if body.kill_switch {
        super::run_cancellation::request_cancel_tx(
            &mut tx,
            company_id,
            super::run_cancellation::LiveRunSelector::Company,
            &actor,
        )
        .await
        .map_err(internal)?
    } else {
        Vec::new()
    };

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
                "maxActiveTasksPerAgent": body.max_active_tasks_per_agent,
                "dailyBudgetCents": body.daily_budget_cents,
                "agentMonthlyBudgetCents": body.agent_monthly_budget_cents,
            },
            "cancelledRunIds": &cancelled_run_ids,
            "impactPreview": impact,
        }),
        &governance,
    );
    // resolve_admin_principal_tx always returns Some(auth) — even for the
    // unauthenticated, claimed-name root_transport_recovery fallback — so
    // `auth.is_some()` can never distinguish them. Match the sibling pattern
    // in company_memory.rs: only a genuinely authenticated principal token
    // stamps origin='system'.
    let origin = if governance["auth_mode"] == "principal_token" {
        "system"
    } else {
        "external"
    };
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
    super::run_cancellation::deliver_live_cancel(company_id, &cancelled_run_ids);
    if body.kill_switch && (!before.kill_switch || !cancelled_run_ids.is_empty()) {
        crate::observability::emit_alert(crate::observability::Alert {
            severity: crate::observability::AlertSeverity::Critical,
            title: "Company kill switch engaged".to_string(),
            message: format!(
                "company {company_id}: kill switch set by {actor}; cancel requested for {} live run(s); governance receipt {receipt_id}",
                cancelled_run_ids.len()
            ),
        });
    }

    let policy = load_policy_snapshot(pool, company_id, body.agent_ref.trim())
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": POLICY_RECEIPT_SCHEMA,
        "receiptId": receipt_id,
        "policy": policy.as_json(),
        "impact": impact,
        "cancelledRunIds": cancelled_run_ids,
    })))
}

const LLM_GATEWAY_POLICY_SCHEMA: &str = "company_os.llm_gateway_policy_receipt.v1";
const MAX_GATEWAY_SPEND_CAP_USD: f64 = 1_000_000.0;
const MAX_GATEWAY_THREAD_TURNS: i32 = 100_000;
const MAX_GATEWAY_COMPLETION_TOKENS_PER_RUN: i32 = 100_000_000;

/// Owner/admin-set model-gateway policy. `None` for a ceiling means "use the
/// `HSM_GATEWAY_DEFAULT_*` environment value, else the platform default"
/// (`model_gateway::resolve_ceiling`); it never means unbounded. The BYO
/// OpenRouter key mode is changed through the credentials flow, not here.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LlmGatewayPolicyBody {
    llm_kill_switch: bool,
    #[serde(default)]
    daily_spend_cap_usd: Option<f64>,
    #[serde(default)]
    monthly_spend_cap_usd: Option<f64>,
    #[serde(default)]
    max_thread_turns: Option<i32>,
    #[serde(default)]
    max_completion_tokens_per_run: Option<i32>,
    reason: String,
    #[serde(default)]
    actor: Option<String>,
}

fn validate_llm_gateway_policy(body: &LlmGatewayPolicyBody) -> Result<String, ApiError> {
    for (name, cap) in [
        ("daily_spend_cap_usd", body.daily_spend_cap_usd),
        ("monthly_spend_cap_usd", body.monthly_spend_cap_usd),
    ] {
        if cap.is_some_and(|value| {
            !value.is_finite() || value <= 0.0 || value > MAX_GATEWAY_SPEND_CAP_USD
        }) {
            return Err(bad_request(format!(
                "{name} must be omitted or between 0 (exclusive) and {MAX_GATEWAY_SPEND_CAP_USD}"
            )));
        }
    }
    if let (Some(daily), Some(monthly)) = (body.daily_spend_cap_usd, body.monthly_spend_cap_usd) {
        if daily > monthly {
            return Err(bad_request(
                "daily_spend_cap_usd must not exceed monthly_spend_cap_usd",
            ));
        }
    }
    if body
        .max_thread_turns
        .is_some_and(|turns| !(1..=MAX_GATEWAY_THREAD_TURNS).contains(&turns))
    {
        return Err(bad_request(format!(
            "max_thread_turns must be omitted or between 1 and {MAX_GATEWAY_THREAD_TURNS}"
        )));
    }
    if body
        .max_completion_tokens_per_run
        .is_some_and(|tokens| !(1..=MAX_GATEWAY_COMPLETION_TOKENS_PER_RUN).contains(&tokens))
    {
        return Err(bad_request(format!(
            "max_completion_tokens_per_run must be omitted or between 1 and {MAX_GATEWAY_COMPLETION_TOKENS_PER_RUN}"
        )));
    }
    validate_reason(&body.reason)
}

async fn llm_gateway_policy_row<'e, E>(
    executor: E,
    company_id: Uuid,
    lock: bool,
) -> Result<Option<Value>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    let sql = format!(
        r#"SELECT openrouter_key_mode, llm_kill_switch,
                  daily_spend_cap_usd::float8 AS daily_spend_cap_usd,
                  monthly_spend_cap_usd::float8 AS monthly_spend_cap_usd,
                  max_thread_turns, max_completion_tokens_per_run, updated_at::text AS updated_at
           FROM company_llm_gateway_policy WHERE company_id=$1{}"#,
        if lock { " FOR UPDATE" } else { "" }
    );
    let row = sqlx::query(&sql)
        .bind(company_id)
        .fetch_optional(executor)
        .await?;
    Ok(row.map(|row| {
        json!({
            "openrouterKeyMode": row.get::<String, _>("openrouter_key_mode"),
            "llmKillSwitch": row.get::<bool, _>("llm_kill_switch"),
            "dailySpendCapUsd": row.get::<Option<f64>, _>("daily_spend_cap_usd"),
            "monthlySpendCapUsd": row.get::<Option<f64>, _>("monthly_spend_cap_usd"),
            "maxThreadTurns": row.get::<Option<i32>, _>("max_thread_turns"),
            "maxCompletionTokensPerRun": row.get::<Option<i32>, _>("max_completion_tokens_per_run"),
            "updatedAt": row.get::<String, _>("updated_at"),
        })
    }))
}

/// Read the stored model-gateway policy (`null` when the company has none and
/// runs on environment or platform defaults).
async fn get_llm_gateway_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let policy = llm_gateway_policy_row(pool, company_id, false)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": LLM_GATEWAY_POLICY_SCHEMA,
        "companyId": company_id,
        "policy": policy,
    })))
}

/// Set the company's model-gateway kill switch and ceilings. Owner/admin only,
/// under the policy authority lock, with a before/after governance receipt in
/// the same transaction. Before this route the table had no writer, so the LLM
/// kill switch and per-company caps could only be changed with raw SQL.
async fn put_llm_gateway_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<LlmGatewayPolicyBody>,
) -> Result<Json<Value>, ApiError> {
    let reason = validate_llm_gateway_policy(&body)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let mut tx = pool.begin().await.map_err(internal)?;
    let claimed_actor = body.actor.as_deref().unwrap_or("");
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, auth) = require_company_admin(
        &mut tx,
        company_id,
        &headers,
        claimed_actor,
        "only an active company owner or admin may change the model gateway policy",
    )
    .await?;
    let before = llm_gateway_policy_row(&mut *tx, company_id, true)
        .await
        .map_err(internal)?;
    sqlx::query(
        r#"INSERT INTO company_llm_gateway_policy
             (company_id,llm_kill_switch,daily_spend_cap_usd,monthly_spend_cap_usd,
              max_thread_turns,max_completion_tokens_per_run,updated_at)
           VALUES($1,$2,$3,$4,$5,$6,now())
           ON CONFLICT(company_id) DO UPDATE SET
             llm_kill_switch=excluded.llm_kill_switch,
             daily_spend_cap_usd=excluded.daily_spend_cap_usd,
             monthly_spend_cap_usd=excluded.monthly_spend_cap_usd,
             max_thread_turns=excluded.max_thread_turns,
             max_completion_tokens_per_run=excluded.max_completion_tokens_per_run,
             updated_at=now()"#,
    )
    .bind(company_id)
    .bind(body.llm_kill_switch)
    .bind(body.daily_spend_cap_usd)
    .bind(body.monthly_spend_cap_usd)
    .bind(body.max_thread_turns)
    .bind(body.max_completion_tokens_per_run)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let after = llm_gateway_policy_row(&mut *tx, company_id, false)
        .await
        .map_err(internal)?;

    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth.as_ref())
            .await
            .map_err(internal)?;
    let origin = if auth.is_some() { "system" } else { "external" };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'authored_llm_gateway_policy_configured','company',$1::text,$3,$4,$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(SqlxJson(with_governance(
        json!({
            "schema": LLM_GATEWAY_POLICY_SCHEMA,
            "reason": reason,
            "before": before,
            "after": after,
        }),
        &governance,
    )))
    .bind(if body.llm_kill_switch {
        "warning"
    } else {
        "info"
    })
    .bind(origin)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    Ok(Json(json!({
        "schema": LLM_GATEWAY_POLICY_SCHEMA,
        "receiptId": receipt_id,
        "policy": after,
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

const COORDINATION_SCHEMA: &str = "company_os.admission_coordination.v1";
const MAX_COORDINATION_ROWS: i64 = 100;
const COORDINATION_WINDOW_HOURS: i32 = 24;
const COORDINATION_ACK_DEADLINE_MINUTES: i32 = 15;

/// Per-channel coordination aggregates over the recent window. Metadata only:
/// counts, sequences, and timestamps — never message bodies, sender lists, or
/// attachment references. Shared by the handler and its ground-truth test.
async fn coordination_channel_rows(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        r#"SELECT c.id, c.kind, c.name, c.bead_id,
                  stats.message_count, stats.distinct_senders, stats.head_sequence,
                  stats.last_message_at, stats.acked_messages, stats.unacked_overdue,
                  lag.cursor_count, lag.max_delivery_lag
             FROM agent_channels c
             JOIN LATERAL (
               SELECT COUNT(*) AS message_count,
                      COUNT(DISTINCT m.sender) AS distinct_senders,
                      MAX(m.sequence) AS head_sequence,
                      MAX(m.created_at) AS last_message_at,
                      COUNT(*) FILTER (WHERE EXISTS (
                        SELECT 1 FROM agent_channel_acks a
                        WHERE a.company_id = m.company_id AND a.message_id = m.id
                      )) AS acked_messages,
                      COUNT(*) FILTER (
                        WHERE m.created_at < now() - make_interval(mins => $4)
                          AND NOT EXISTS (
                            SELECT 1 FROM agent_channel_acks a
                            WHERE a.company_id = m.company_id AND a.message_id = m.id
                          )
                      ) AS unacked_overdue
                 FROM agent_channel_messages m
                WHERE m.company_id = c.company_id AND m.channel_id = c.id
                  AND m.created_at > now() - make_interval(hours => $3)
             ) stats ON stats.message_count > 0
             LEFT JOIN LATERAL (
               SELECT COUNT(*) AS cursor_count,
                      MAX(GREATEST(stats.head_sequence - cur.delivered_through, 0)) AS max_delivery_lag
                 FROM agent_channel_cursors cur
                WHERE cur.company_id = c.company_id AND cur.channel_id = c.id
             ) lag ON true
            WHERE c.company_id = $1
            ORDER BY stats.last_message_at DESC
            LIMIT $2"#,
    )
    .bind(company_id)
    .bind(MAX_COORDINATION_ROWS)
    .bind(COORDINATION_WINDOW_HOURS)
    .bind(COORDINATION_ACK_DEADLINE_MINUTES)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "channel_id": row.get::<Uuid, _>("id"),
                "kind": row.get::<String, _>("kind"),
                "name": row.get::<Option<String>, _>("name"),
                "bead_id": row.get::<Option<String>, _>("bead_id"),
                "messages": row.get::<i64, _>("message_count"),
                "distinct_senders": row.get::<i64, _>("distinct_senders"),
                "head_sequence": row.get::<i64, _>("head_sequence"),
                "last_message_at": row.get::<chrono::DateTime<chrono::Utc>, _>("last_message_at"),
                "acked_messages": row.get::<i64, _>("acked_messages"),
                "unacked_overdue": row.get::<i64, _>("unacked_overdue"),
                "delivery_cursors": row.get::<i64, _>("cursor_count"),
                "max_delivery_lag": row.get::<Option<i64>, _>("max_delivery_lag"),
            })
        })
        .collect())
}

/// Operator projection of coordination-mail health for parallel rollout
/// decisions (bead hsm-agent-flywheel-operator-rollout-bat): per active
/// channel, delivery and acknowledgement evidence over the recent window —
/// message/ack counts, overdue unacknowledged messages, and worst delivery
/// cursor lag. Read-only and advisory: chat/presence never grants authority,
/// and this projection exposes no message bodies or attachment references.
async fn admission_coordination_evidence(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let channels = coordination_channel_rows(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": COORDINATION_SCHEMA,
        "window_hours": COORDINATION_WINDOW_HOURS,
        "ack_deadline_minutes": COORDINATION_ACK_DEADLINE_MINUTES,
        // Truncation is explicit, never silent.
        "truncated": channels.len() as i64 == MAX_COORDINATION_ROWS,
        "channels": channels,
    })))
}

const SELECTION_SCHEMA: &str = "company_os.admission_selection.v1";
const MAX_SELECTION_ROWS: i64 = 100;
const SELECTION_WINDOW_HOURS: i32 = 24;

/// Recent capability-aware selection decisions over the window: the score
/// EXPLANATION an operator needs to judge why a task/agent was admitted — score,
/// component breakdown, required vs matched skills, capability fit, the
/// recommendation, and the authoring receipt. The main admission projection only
/// exposes the decision id; this exposes the reasoning behind it. Metadata only
/// (every field is decision evidence, no free-text bodies); shared by the handler
/// and its ground-truth test.
async fn selection_decision_rows(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, task_id, agent_ref, selector_version, score,
                score_components, required_skills, matched_skills,
                capability_fit, recommendation, receipt_id, created_at
           FROM company_flywheel_selection_decisions
          WHERE company_id = $1
            AND created_at > now() - make_interval(hours => $3)
          ORDER BY created_at DESC
          LIMIT $2",
    )
    .bind(company_id)
    .bind(MAX_SELECTION_ROWS)
    .bind(SELECTION_WINDOW_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "decision_id": row.get::<Uuid, _>("id"),
                "task_id": row.get::<Uuid, _>("task_id"),
                "agent_ref": row.get::<Option<String>, _>("agent_ref"),
                "selector_version": row.get::<String, _>("selector_version"),
                "score": row.get::<i64, _>("score"),
                "score_components": row.get::<SqlxJson<Value>, _>("score_components").0,
                "required_skills": row.get::<SqlxJson<Value>, _>("required_skills").0,
                "matched_skills": row.get::<SqlxJson<Value>, _>("matched_skills").0,
                "capability_fit": row.get::<String, _>("capability_fit"),
                "recommendation": row.get::<SqlxJson<Value>, _>("recommendation").0,
                "receipt_id": row.get::<Uuid, _>("receipt_id"),
                "at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
            })
        })
        .collect())
}

/// Operator projection of the explainable selector's recent decisions (bead
/// hsm-agent-flywheel-operator-rollout-bat): the score explanation behind each
/// admission — components, skill match, and capability fit — so an operator can
/// judge a candidate rather than trust an opaque score. Read-only and advisory:
/// the decisions are append-only ledger rows, and this view grants no authority.
async fn admission_selection_decisions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let decisions = selection_decision_rows(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": SELECTION_SCHEMA,
        "window_hours": SELECTION_WINDOW_HOURS,
        // Truncation is explicit, never silent.
        "truncated": decisions.len() as i64 == MAX_SELECTION_ROWS,
        "decisions": decisions,
    })))
}

const CLAIM_SCHEMA: &str = "company_os.admission_claims.v1";
const MAX_CLAIM_ROWS: i64 = 100;
const CLAIM_WINDOW_HOURS: i32 = 24;

/// Recent claim handoffs: which selection decisions were actually claimed into a
/// bead-outbox operation, and that operation's status. This is the
/// candidate -> claim -> outcome bridge an operator watches to see whether a
/// scored admission became real governed work. Metadata only (ids, score, fit,
/// operation kind/status, timestamps — no bodies); shared by handler and test.
async fn claim_handoff_rows(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT h.decision_id, h.operation_id, h.created_at AS claimed_at,
                d.task_id, d.score, d.capability_fit,
                op.operation, op.status AS operation_status
           FROM company_flywheel_claim_handoffs h
           JOIN company_flywheel_selection_decisions d
             ON d.company_id = h.company_id AND d.id = h.decision_id
           JOIN company_bead_outbox_operations op
             ON op.company_id = h.company_id AND op.id = h.operation_id
          WHERE h.company_id = $1
            AND h.created_at > now() - make_interval(hours => $3)
          ORDER BY h.created_at DESC
          LIMIT $2",
    )
    .bind(company_id)
    .bind(MAX_CLAIM_ROWS)
    .bind(CLAIM_WINDOW_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "decision_id": row.get::<Uuid, _>("decision_id"),
                "operation_id": row.get::<Uuid, _>("operation_id"),
                "task_id": row.get::<Uuid, _>("task_id"),
                "score": row.get::<i64, _>("score"),
                "capability_fit": row.get::<String, _>("capability_fit"),
                "operation": row.get::<String, _>("operation"),
                "operation_status": row.get::<String, _>("operation_status"),
                "claimed_at": row.get::<chrono::DateTime<chrono::Utc>, _>("claimed_at"),
            })
        })
        .collect())
}

/// Operator projection of selection -> claim handoffs (bead
/// hsm-agent-flywheel-operator-rollout-bat): which scored decisions became
/// claimed bead-outbox operations and how those operations resolved. Read-only
/// and advisory — the handoffs are append-only ledger rows and this view grants
/// no authority.
async fn admission_claims(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let claims = claim_handoff_rows(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": CLAIM_SCHEMA,
        "window_hours": CLAIM_WINDOW_HOURS,
        // Truncation is explicit, never silent.
        "truncated": claims.len() as i64 == MAX_CLAIM_ROWS,
        "claims": claims,
    })))
}

const MEMORY_EVIDENCE_SCHEMA: &str = "company_os.admission_memory_evidence.v1";
const MAX_EVIDENCE_ROWS: i64 = 100;
const EVIDENCE_WINDOW_HOURS: i32 = 24;

/// Recent bounded memory/outcome evidence snapshots the selector captured for a
/// bead: the gate and capacity summaries, the snapshot digest, and freshness
/// (whether the captured evidence has expired). This is what an operator
/// inspects to judge whether a selection rested on live or stale context.
/// Metadata only (structured summaries, digests, timestamps — no bodies); shared
/// by handler and test.
async fn bead_evidence_rows(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, bead_id, task_id, snapshot_digest, source_revision,
                gate_summary, capacity_summary, receipt_id,
                captured_at, expires_at, (expires_at < now()) AS stale
           FROM company_flywheel_bead_evidence
          WHERE company_id = $1
            AND created_at > now() - make_interval(hours => $3)
          ORDER BY created_at DESC
          LIMIT $2",
    )
    .bind(company_id)
    .bind(MAX_EVIDENCE_ROWS)
    .bind(EVIDENCE_WINDOW_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            json!({
                "evidence_id": row.get::<Uuid, _>("id"),
                "bead_id": row.get::<String, _>("bead_id"),
                "task_id": row.get::<Uuid, _>("task_id"),
                "snapshot_digest": row.get::<String, _>("snapshot_digest"),
                "source_revision": row.get::<String, _>("source_revision"),
                "gate_summary": row.get::<SqlxJson<Value>, _>("gate_summary").0,
                "capacity_summary": row.get::<SqlxJson<Value>, _>("capacity_summary").0,
                "receipt_id": row.get::<Uuid, _>("receipt_id"),
                "captured_at": row.get::<chrono::DateTime<chrono::Utc>, _>("captured_at"),
                "expires_at": row.get::<chrono::DateTime<chrono::Utc>, _>("expires_at"),
                "stale": row.get::<bool, _>("stale"),
            })
        })
        .collect())
}

/// Operator projection of the selector's bounded memory evidence (bead
/// hsm-agent-flywheel-operator-rollout-bat): the gate/capacity snapshots behind
/// selection, with an explicit freshness flag so an operator can spot a decision
/// that rested on expired context. Read-only and advisory.
async fn admission_memory_evidence(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let evidence = bead_evidence_rows(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": MEMORY_EVIDENCE_SCHEMA,
        "window_hours": EVIDENCE_WINDOW_HOURS,
        // Truncation is explicit, never silent.
        "truncated": evidence.len() as i64 == MAX_EVIDENCE_ROWS,
        "evidence": evidence,
    })))
}

const OVERRIDE_SCHEMA: &str = "company_os.admission_overrides.v1";
const OVERRIDE_RECEIPT_SCHEMA: &str = "company_os.admission_override_receipt.v1";
const MAX_OVERRIDE_ROWS: i64 = 100;
const OVERRIDE_WINDOW_HOURS: i32 = 24;
const MAX_OVERRIDE_REASON: usize = 500;

/// Effective state is DERIVED from the append-only ledger using the exact
/// canonical predicate enforced by `company-os-core` admission.
const EFFECTIVE_OVERRIDE_SQL: &str = super::task_admission::EFFECTIVE_OPERATOR_OVERRIDE_SQL;

#[derive(Clone, Debug, Deserialize)]
struct OverrideBody {
    task_id: Uuid,
    /// `hold` withholds a candidate from admission; `release` deliberately
    /// clears an existing hold going forward.
    directive: String,
    reason: String,
    #[serde(default)]
    actor: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct OverrideRollbackBody {
    /// The hold/release row being reverted as a correction.
    override_id: Uuid,
    reason: String,
    #[serde(default)]
    actor: Option<String>,
}

fn conflict(message: impl Into<String>) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": message.into() })),
    )
}

/// A receipt-backed action must say why, in bounded operator prose. Character
/// counting matches the table's `char_length` CHECK so validation and storage
/// agree on what "too long" means.
fn validate_reason(reason: &str) -> Result<String, ApiError> {
    let trimmed = reason.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_OVERRIDE_REASON {
        return Err(bad_request(format!(
            "reason must contain 1 to {MAX_OVERRIDE_REASON} characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// Authenticate the caller as an active owner/admin of this company inside the
/// mutating transaction. When a principal token is presented (or the company
/// already has a usable owner/admin credential), this demands a *resolved*
/// principal. Only while the company has no usable owner/admin credential yet
/// does `resolve_admin_principal_tx` fall back to the caller's claimed name
/// (`root_transport_recovery`) — still gated by the owner/admin role check
/// below, and distinguishable downstream via `auth_mode`.
async fn require_company_admin(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    claimed_actor: &str,
    forbidden_message: &str,
) -> Result<(String, Option<Value>), ApiError> {
    let (actor, auth) =
        resolve_admin_principal_tx(tx, company_id, headers, claimed_actor, "operator").await?;
    // Authority principals are humans: a row wired to a model adapter carries
    // no owner/admin authority whatever its `role` says (review finding AG-3,
    // same predicate as `http_ops::admit_company_mutation_guard`).
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    if !is_admin {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": forbidden_message })),
        ));
    }
    Ok((actor, auth))
}

fn override_row_json(row: &sqlx::postgres::PgRow) -> Value {
    json!({
        "id": row.get::<Uuid, _>("id"),
        "task_id": row.get::<Uuid, _>("task_id"),
        "action": row.get::<String, _>("action"),
        "reason": row.get::<String, _>("reason"),
        "actor": row.get::<String, _>("actor"),
        "receipt_id": row.get::<Uuid, _>("receipt_id"),
        "ledger_sequence": row.get::<i64, _>("ledger_sequence"),
        "created_at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
    })
}

/// The overrides in force right now, one per task. Shared by the projection
/// handler, the mutation responses, and the ground-truth tests.
async fn effective_override_rows(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(EFFECTIVE_OVERRIDE_SQL)
        .bind(company_id)
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().map(override_row_json).collect())
}

/// Test-only helper: task ids currently withheld by an operator hold, derived
/// from the same ledger expression `effective_override_rows` uses. The
/// production admission read model gets held state from
/// `effective_override_rows`/`override_by_task`, not from this function.
#[cfg(test)]
async fn held_task_ids(pool: &PgPool, company_id: Uuid) -> Result<HashSet<Uuid>, sqlx::Error> {
    let sql =
        format!("SELECT task_id FROM ({EFFECTIVE_OVERRIDE_SQL}) effective WHERE action='hold'");
    let rows: Vec<Uuid> = sqlx::query_scalar(&sql)
        .bind(company_id)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().collect())
}

/// The effective override for a single task, read inside the mutating
/// transaction so a hold/release decision is made against current ledger truth.
async fn effective_override_for_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<(Uuid, String)>, sqlx::Error> {
    let sql = format!(
        "SELECT id, action FROM ({EFFECTIVE_OVERRIDE_SQL}) effective WHERE task_id = $2 LIMIT 1"
    );
    let row = sqlx::query(&sql)
        .bind(company_id)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(row.map(|row| (row.get::<Uuid, _>("id"), row.get::<String, _>("action"))))
}

/// Recent override ledger entries, including rollbacks, over a bounded window.
async fn override_ledger_rows(pool: &PgPool, company_id: Uuid) -> Result<Vec<Value>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, task_id, action, supersedes_id, reason, actor, receipt_id,
                ledger_sequence, created_at
           FROM company_flywheel_admission_overrides
          WHERE company_id = $1
            AND created_at > now() - make_interval(hours => $3)
          ORDER BY ledger_sequence DESC
          LIMIT $2",
    )
    .bind(company_id)
    .bind(MAX_OVERRIDE_ROWS)
    .bind(OVERRIDE_WINDOW_HOURS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let mut entry = override_row_json(row);
            entry["supersedes_id"] = json!(row.get::<Option<Uuid>, _>("supersedes_id"));
            entry
        })
        .collect())
}

/// Operator projection of admission overrides (bead
/// hsm-agent-flywheel-operator-rollout-bat): what is held right now and why,
/// plus the recent action trail including rollbacks. Read-only; the mutations
/// below are the only way to change it.
async fn admission_overrides(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let effective = effective_override_rows(pool, company_id)
        .await
        .map_err(internal)?;
    let ledger = override_ledger_rows(pool, company_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "schema": OVERRIDE_SCHEMA,
        "window_hours": OVERRIDE_WINDOW_HOURS,
        // Truncation is explicit, never silent.
        "truncated": ledger.len() as i64 == MAX_OVERRIDE_ROWS,
        "effective": effective,
        "ledger": ledger,
        "authority": "An operator override withholds admission; it never grants it.",
    })))
}

/// Withhold a candidate from admission (`hold`), or deliberately clear an
/// existing hold (`release`). Authenticated owner/admin only, and receipt-backed
/// in the same transaction as the ledger row.
///
/// A `release` clears an operator hold and nothing else: it cannot force a
/// candidate past dependencies, gates, evidence freshness, capacity, or budget,
/// which remain owned by Company OS admission.
async fn apply_override(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<OverrideBody>,
) -> Result<Json<Value>, ApiError> {
    let directive = body.directive.trim().to_ascii_lowercase();
    if !matches!(directive.as_str(), "hold" | "release") {
        return Err(bad_request("directive must be 'hold' or 'release'"));
    }
    let reason = validate_reason(&body.reason)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let mut tx = pool.begin().await.map_err(internal)?;
    let claimed_actor = body.actor.as_deref().unwrap_or("");
    // zwzy D1 (admin-only class): canonical authority lock inside the handler's
    // own transaction, before the admin revalidation.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, auth) = require_company_admin(
        &mut tx,
        company_id,
        &headers,
        claimed_actor,
        "only an active company owner or admin may override admission",
    )
    .await?;

    // Resolve the task explicitly: a bare FK violation would surface as a 500.
    let task = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(body.task_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if task.is_none() {
        return Err(bad_request("task_id must identify a task in this company"));
    }

    let current = effective_override_for_task_tx(&mut tx, company_id, body.task_id)
        .await
        .map_err(internal)?;
    let currently_held = current.as_ref().is_some_and(|(_, action)| action == "hold");
    // Refuse no-op and duplicate actions: two live holds on one task would make
    // "roll back the hold" ambiguous.
    if directive == "hold" && currently_held {
        return Err(conflict(
            "this task is already held by an active operator override",
        ));
    }
    if directive == "release" && !currently_held {
        return Err(conflict("this task has no active operator hold to release"));
    }

    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth.as_ref())
            .await
            .map_err(internal)?;
    let receipt_payload = with_governance(
        json!({
            "schema": OVERRIDE_RECEIPT_SCHEMA,
            "action": directive,
            "taskId": body.task_id,
            "reason": reason,
            "previousOverride": current.as_ref().map(|(id, action)| json!({
                "id": id,
                "action": action,
            })),
            "note": "An operator override withholds admission; it never grants it. Company OS still rechecks dependencies, gates, evidence, capacity, budgets, and authority at handoff.",
        }),
        &governance,
    );
    // resolve_admin_principal_tx always returns Some(auth) — even for the
    // unauthenticated, claimed-name root_transport_recovery fallback — so
    // `auth.is_some()` can never distinguish them. Match the sibling pattern
    // in company_memory.rs: only a genuinely authenticated principal token
    // stamps origin='system'.
    let origin = if governance["auth_mode"] == "principal_token" {
        "system"
    } else {
        "external"
    };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'authored_admission_override_applied','task',$3,$4,'info',$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(body.task_id.to_string())
    .bind(SqlxJson(receipt_payload))
    .bind(origin)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let override_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_admission_overrides
             (company_id,task_id,action,reason,actor,receipt_id)
           VALUES($1,$2,$3,$4,$5,$6)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.task_id)
    .bind(&directive)
    .bind(&reason)
    .bind(&actor)
    .bind(receipt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    Ok(Json(json!({
        "schema": OVERRIDE_RECEIPT_SCHEMA,
        "receiptId": receipt_id,
        "overrideId": override_id,
        "taskId": body.task_id,
        "action": directive,
        "held": directive == "hold",
    })))
}

/// Revert one prior override as a correction, naming the row it undoes. This is
/// distinct from `release`: a release is a new forward decision ("we held it,
/// now we deliberately let it go"), whereas a rollback records that the override
/// should not have been applied. Both are authenticated and receipt-backed; the
/// ledger keeps both, so the audit trail never loses the original action.
async fn rollback_override(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<OverrideRollbackBody>,
) -> Result<Json<Value>, ApiError> {
    let reason = validate_reason(&body.reason)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let mut tx = pool.begin().await.map_err(internal)?;
    let claimed_actor = body.actor.as_deref().unwrap_or("");
    // zwzy D1 (admin-only class): canonical authority lock inside the handler's
    // own transaction, before the admin revalidation.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, auth) = require_company_admin(
        &mut tx,
        company_id,
        &headers,
        claimed_actor,
        "only an active company owner or admin may roll back an admission override",
    )
    .await?;

    // Tenant-scoped lookup: an override id from another company must read as
    // absent, never as a rollback target.
    let target = sqlx::query(
        "SELECT override_row.id, override_row.task_id, override_row.action
           FROM company_flywheel_admission_overrides override_row
           JOIN tasks task
             ON task.company_id=override_row.company_id
            AND task.id=override_row.task_id
          WHERE override_row.company_id=$1 AND override_row.id=$2
          FOR UPDATE OF task",
    )
    .bind(company_id)
    .bind(body.override_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(target) = target else {
        return Err(bad_request(
            "override_id must identify an override in this company",
        ));
    };
    let target_task: Uuid = target.get("task_id");
    let target_action: String = target.get("action");
    if !matches!(target_action.as_str(), "hold" | "release") {
        return Err(bad_request(
            "only a hold or release may be rolled back, not another rollback",
        ));
    }
    let already_reverted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_flywheel_admission_overrides
                        WHERE company_id=$1 AND supersedes_id=$2)",
    )
    .bind(company_id)
    .bind(body.override_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if already_reverted {
        return Err(conflict("this override has already been rolled back"));
    }

    let governance =
        governance_context_tx(&mut tx, company_id, &actor, SCOPE_POLICY, auth.as_ref())
            .await
            .map_err(internal)?;
    let receipt_payload = with_governance(
        json!({
            "schema": OVERRIDE_RECEIPT_SCHEMA,
            "action": "rollback",
            "taskId": target_task,
            "reason": reason,
            "revertedOverride": {
                "id": body.override_id,
                "action": target_action,
            },
            "note": "Rollback reverts one operator override. Admission still rechecks dependencies, gates, evidence, capacity, budgets, and authority at handoff.",
        }),
        &governance,
    );
    // resolve_admin_principal_tx always returns Some(auth) — even for the
    // unauthenticated, claimed-name root_transport_recovery fallback — so
    // `auth.is_some()` can never distinguish them. Match the sibling pattern
    // in company_memory.rs: only a genuinely authenticated principal token
    // stamps origin='system'.
    let origin = if governance["auth_mode"] == "principal_token" {
        "system"
    } else {
        "external"
    };
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'authored_admission_override_rolled_back','task',$3,$4,'info',$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(target_task.to_string())
    .bind(SqlxJson(receipt_payload))
    .bind(origin)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;

    let rollback_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_flywheel_admission_overrides
             (company_id,task_id,action,supersedes_id,reason,actor,receipt_id)
           VALUES($1,$2,'rollback',$3,$4,$5,$6)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(target_task)
    .bind(body.override_id)
    .bind(&reason)
    .bind(&actor)
    .bind(receipt_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    // Derive the state produced by this rollback while its task-row lock is
    // still held. A later writer may proceed after commit, but cannot rewrite
    // what this mutation reports as its own result.
    let restored = effective_override_for_task_tx(&mut tx, company_id, target_task)
        .await
        .map_err(internal)?
        .is_some_and(|(_, action)| action == "hold");
    tx.commit().await.map_err(internal)?;

    Ok(Json(json!({
        "schema": OVERRIDE_RECEIPT_SCHEMA,
        "receiptId": receipt_id,
        "rollbackId": rollback_id,
        "taskId": target_task,
        "action": "rollback",
        "revertedOverrideId": body.override_id,
        "held": restored,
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
            "/api/company/companies/:company_id/admission-control/llm-gateway-policy",
            get(get_llm_gateway_policy).put(put_llm_gateway_policy),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/lease-conflicts",
            get(admission_lease_conflicts),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/coordination-evidence",
            get(admission_coordination_evidence),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/selection-decisions",
            get(admission_selection_decisions),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/claims",
            get(admission_claims),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/memory-evidence",
            get(admission_memory_evidence),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/overrides",
            get(admission_overrides).post(apply_override),
        )
        .route(
            "/api/company/companies/:company_id/admission-control/overrides/rollback",
            post(rollback_override),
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
            max_active_tasks_per_agent: None,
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
        invalid = body();
        invalid.max_active_tasks_per_agent = Some(0);
        assert!(validate_policy(&invalid).is_err());
        invalid.max_active_tasks_per_agent = Some(65);
        assert!(validate_policy(&invalid).is_err());
    }

    fn gateway_body() -> LlmGatewayPolicyBody {
        LlmGatewayPolicyBody {
            llm_kill_switch: false,
            daily_spend_cap_usd: Some(40.0),
            monthly_spend_cap_usd: Some(400.0),
            max_thread_turns: Some(300),
            max_completion_tokens_per_run: Some(250_000),
            reason: "raise ceilings for the month-end close".into(),
            actor: None,
        }
    }

    #[test]
    fn gateway_policy_validation_rejects_non_ceilings_and_missing_reason() {
        assert!(validate_llm_gateway_policy(&gateway_body()).is_ok());
        let omitted = LlmGatewayPolicyBody {
            daily_spend_cap_usd: None,
            monthly_spend_cap_usd: None,
            max_thread_turns: None,
            max_completion_tokens_per_run: None,
            ..gateway_body()
        };
        assert!(
            validate_llm_gateway_policy(&omitted).is_ok(),
            "an omitted ceiling falls back to the platform default"
        );
        for invalid in [
            LlmGatewayPolicyBody {
                daily_spend_cap_usd: Some(0.0),
                ..gateway_body()
            },
            LlmGatewayPolicyBody {
                daily_spend_cap_usd: Some(f64::NAN),
                ..gateway_body()
            },
            LlmGatewayPolicyBody {
                monthly_spend_cap_usd: Some(-1.0),
                ..gateway_body()
            },
            LlmGatewayPolicyBody {
                daily_spend_cap_usd: Some(500.0),
                ..gateway_body()
            },
            LlmGatewayPolicyBody {
                max_thread_turns: Some(0),
                ..gateway_body()
            },
            LlmGatewayPolicyBody {
                max_completion_tokens_per_run: Some(-5),
                ..gateway_body()
            },
            LlmGatewayPolicyBody {
                reason: "   ".into(),
                ..gateway_body()
            },
        ] {
            assert!(
                validate_llm_gateway_policy(&invalid).is_err(),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn missing_policy_is_never_executable() {
        let snapshot = PolicySnapshot {
            configured: false,
            autonomy_enabled: false,
            kill_switch: false,
            max_concurrent_runs: None,
            max_active_tasks_per_agent: None,
            daily_budget_cents: None,
            active_company_runs: 0,
            daily_spend_cents: 0,
            agent_id: None,
            agent_ref: "codex".into(),
            agent_exists: true,
            agent_monthly_budget_cents: None,
            agent_monthly_spend_cents: 0,
            unresolved_agent_spend_events: 0,
            unresolved_agent_spend_cents: 0,
            updated_by: None,
            updated_at: None,
        };
        assert_eq!(snapshot.blocking_reason(), Some("capacity_policy_missing"));
        assert_eq!(snapshot.executable_slots(), 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn admission_snapshot_uses_immutable_agent_identity_and_surfaces_unresolved_spend(
        pool: PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('admission-spend-identity','Admission Spend Identity') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,2,100)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let original_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'Worker','active',1000) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let collision_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'worker','active',1000) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'Worker','llm',1.00)",
        )
        .bind(company_id)
        .bind(original_id)
        .execute(&pool)
        .await
        .unwrap();

        let original = load_policy_snapshot(&pool, company_id, "Worker")
            .await
            .unwrap();
        assert_eq!(original.agent_id, Some(original_id));
        assert_eq!(original.agent_monthly_spend_cents, 100);
        let collision = load_policy_snapshot(&pool, company_id, "worker")
            .await
            .unwrap();
        assert_eq!(collision.agent_id, Some(collision_id));
        assert_eq!(collision.agent_monthly_spend_cents, 0);

        sqlx::query("UPDATE company_agents SET name='retired-worker' WHERE id=$1")
            .bind(original_id)
            .execute(&pool)
            .await
            .unwrap();
        let reused_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'Worker','active',1000) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let reused = load_policy_snapshot(&pool, company_id, "Worker")
            .await
            .unwrap();
        assert_eq!(reused.agent_id, Some(reused_id));
        assert_eq!(reused.agent_monthly_spend_cents, 0);

        sqlx::query(
            "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'historical-owner','llm',0.01)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let unresolved = load_policy_snapshot(&pool, company_id, "Worker")
            .await
            .unwrap();
        assert_eq!(unresolved.unresolved_agent_spend_events, 1);
        assert_eq!(unresolved.unresolved_agent_spend_cents, 1);
        assert_eq!(
            unresolved.blocking_reason(),
            Some("agent_spend_identity_unresolved")
        );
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
        // A held candidate points the operator at the override they can
        // release or roll back, not at the blockers underneath it.
        assert_eq!(
            next_action("held", "operator_override_hold")["kind"],
            "review_override"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn linked_beads_scope_excludes_uncorrelated_company_tasks_before_limit(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('admission-linked-beads','Admission Linked Beads') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        // Higher priority than the bead-linked task: if the linked-beads filter
        // were applied after the LIMIT instead of in the WHERE clause, this row
        // would consume the one requested slot and hide the bead-linked task.
        sqlx::query(
            "INSERT INTO tasks(company_id,title,priority,display_number) VALUES($1,'Uncorrelated task',100,1)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let bead_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,priority,display_number) VALUES($1,'Bead-linked task',1,2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO bead_task_correlations(company_id,task_id,bead_id,phase,provenance,created_by)
             VALUES($1,$2,'br-1','linked','test','test')",
        )
        .bind(company_id)
        .bind(bead_task_id)
        .execute(&pool)
        .await
        .unwrap();

        let response = admission_control(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-admission-linked-beads"),
                Some(pool),
            )),
            Path(company_id),
            Query(AdmissionQuery {
                agent_ref: None,
                limit: 1,
                linked_beads_only: true,
            }),
        )
        .await
        .expect("admission control")
        .0;
        let decisions = response["decisions"].as_array().expect("decisions array");
        assert_eq!(
            decisions.len(),
            1,
            "the bead-linked task must survive the limit even though a higher-priority, uncorrelated task exists"
        );
        assert_eq!(
            decisions[0]["taskId"].as_str().unwrap(),
            bead_task_id.to_string()
        );
    }
}

#[cfg(test)]
mod lease_conflict_tests {
    use super::super::agent_file_leases::{acquire, AcquireOutcome, AcquireRequest, LeaseMode};
    use super::{admission_lease_conflicts, ConsoleState, Path, State};
    use serde_json::json;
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
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

        let response = admission_lease_conflicts(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-admission-lease-conflicts"),
                Some(pool.clone()),
            )),
            Path(company_id),
        )
        .await
        .expect("lease conflict projection")
        .0;
        let active = response["active_exclusive"]
            .as_array()
            .expect("active array");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0]["path"], "src/hot.rs");
        assert_eq!(active[0]["agent_id"], "coder-a");
        assert_eq!(active[0]["mode"], "exclusive");
        let conflicts = response["recent_conflicts"]
            .as_array()
            .expect("conflicts array");
        assert_eq!(
            conflicts.len(),
            1,
            "the refused acquisition is a receipted conflict"
        );
        assert_eq!(conflicts[0]["path"], "src/hot.rs");
        assert_eq!(conflicts[0]["agent_id"], "coder-b");

        // Tenant isolation: the other company sees nothing.
        let foreign_response = admission_lease_conflicts(
            State(ConsoleState::new(
                std::path::PathBuf::from("/tmp/hsm-admission-lease-conflicts-foreign"),
                Some(pool),
            )),
            Path(other_company),
        )
        .await
        .expect("foreign lease projection")
        .0;
        assert!(foreign_response["active_exclusive"]
            .as_array()
            .is_some_and(Vec::is_empty));
        assert!(foreign_response["recent_conflicts"]
            .as_array()
            .is_some_and(Vec::is_empty));
    }
}

#[cfg(test)]
mod coordination_evidence_tests {
    use super::super::agent_channel::{
        acknowledge, advance_cursor, ensure_channel, send_message, ChannelSpec, EnvelopeScope,
    };
    use super::coordination_channel_rows;
    use serde_json::{json, Value};
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Coordination Co', '/tmp/coordination', '{}')
               RETURNING id"#,
        )
        .bind(format!("coordination-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    /// The projection against the real channel ledger: send/ack/cursor ground
    /// truth aggregates per channel, an old unacknowledged message counts as
    /// overdue, no message body leaks, and a foreign tenant sees nothing.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn coordination_ground_truth_aggregates_acks_overdue_and_lag_tenant_scoped(pool: PgPool) {
        let company_id = company(&pool).await;
        let other_company = company(&pool).await;
        let scope = EnvelopeScope {
            task_id: None,
            run_id: None,
            attempt: None,
            bead_id: None,
        };
        let channel = ensure_channel(
            &pool,
            company_id,
            &ChannelSpec::Direct {
                a: "coder-a".into(),
                b: "coder-b".into(),
            },
            "coder-a",
        )
        .await
        .expect("channel");

        let (acked_msg, _) = send_message(
            &pool,
            company_id,
            channel.id,
            "coder-a",
            "m1",
            "claiming src/hot.rs",
            json!([]),
            &scope,
        )
        .await
        .expect("send m1");
        assert!(acknowledge(&pool, company_id, acked_msg.id, "coder-b")
            .await
            .expect("ack m1"));

        // The message ledger is append-only (no UPDATE), so the overdue case
        // is a directly inserted ledger-shaped row: unacknowledged, past the
        // ack deadline, inside the 24h activity window.
        let overdue_seq = acked_msg.sequence + 1;
        sqlx::query(
            r#"INSERT INTO agent_channel_messages
                   (company_id, channel_id, sequence, sender, idempotency_key,
                    body, attachment_refs, created_at)
               VALUES ($1, $2, $3, 'coder-a', 'm2',
                       'SECRET-BODY-MUST-NOT-LEAK', '[]'::jsonb, now() - interval '1 hour')"#,
        )
        .bind(company_id)
        .bind(channel.id)
        .bind(overdue_seq)
        .execute(&pool)
        .await
        .expect("insert overdue m2");

        // coder-b has durably received only the first message.
        advance_cursor(&pool, company_id, channel.id, "coder-b", acked_msg.sequence)
            .await
            .expect("cursor");

        let rows = coordination_channel_rows(&pool, company_id)
            .await
            .expect("rows");
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["channel_id"], json!(channel.id));
        assert_eq!(row["kind"], json!("direct"));
        assert_eq!(row["messages"], json!(2));
        assert_eq!(row["distinct_senders"], json!(1));
        assert_eq!(row["head_sequence"], json!(overdue_seq));
        assert_eq!(row["acked_messages"], json!(1));
        assert_eq!(
            row["unacked_overdue"],
            json!(1),
            "the backdated unacknowledged message is overdue evidence"
        );
        assert_eq!(row["delivery_cursors"], json!(1));
        assert_eq!(
            row["max_delivery_lag"],
            json!(overdue_seq - acked_msg.sequence)
        );
        // Metadata only: the projection must not carry message content.
        let serialized = serde_json::to_string::<Value>(row).unwrap();
        assert!(!serialized.contains("SECRET-BODY-MUST-NOT-LEAK"));

        // Tenant isolation: the other company sees no channels at all.
        let foreign = coordination_channel_rows(&pool, other_company)
            .await
            .expect("foreign rows");
        assert!(foreign.is_empty());
    }
}

#[cfg(test)]
mod selection_decision_tests {
    use super::{bead_evidence_rows, claim_handoff_rows, selection_decision_rows};
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Admission Co', '/tmp/admission', '{}')
               RETURNING id"#,
        )
        .bind(format!("selection-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    /// Seeds a selection decision and returns (decision_id, task_id, receipt_id)
    /// so a claim-handoff test can link it to a claimed operation.
    async fn seed_decision(pool: &PgPool, company_id: Uuid, score: i64) -> (Uuid, Uuid, Uuid) {
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Selection task', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id)
               VALUES ($1, 'selector', 'flywheel_selection', 'task', $2)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(pool)
        .await
        .expect("receipt");
        let author = crate::company_os::flywheel_selector::tests::seed_selection_test_author(
            pool, company_id,
        )
        .await;
        let decision_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_flywheel_selection_decisions
                 (company_id, task_id, agent_ref, idempotency_key, selector_version,
                  score, score_components, required_skills, matched_skills,
                  capability_fit, recommendation, created_by, receipt_id,
                  author_principal_kind, author_principal_id, author_principal_token_id)
               VALUES ($1, $2, 'codex', $3, 'selector-v1', $4,
                  '{"skill":50,"recency":37}'::jsonb, '["rust"]'::jsonb, '["rust"]'::jsonb,
                  'exact', '{"admit":true}'::jsonb, 'selection-test-author', $5,
                  'company_agent', $6, $7)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(format!("idem-{}", Uuid::new_v4()))
        .bind(score)
        .bind(receipt_id)
        .bind(author.principal_id)
        .bind(author.principal_token_id)
        .fetch_one(pool)
        .await
        .expect("decision");
        (decision_id, task_id, receipt_id)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn selection_decisions_project_the_score_explanation(pool: PgPool) {
        let company_id = company(&pool).await;
        seed_decision(&pool, company_id, 87).await;

        let rows = selection_decision_rows(&pool, company_id)
            .await
            .expect("rows");
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        // The operator sees WHY a candidate was admitted: score, component
        // breakdown, required vs matched skills, capability fit, recommendation.
        assert_eq!(row["score"], 87);
        assert_eq!(row["capability_fit"], "exact");
        assert_eq!(row["score_components"]["skill"], 50);
        assert_eq!(row["required_skills"][0], "rust");
        assert_eq!(row["matched_skills"][0], "rust");
        assert_eq!(row["selector_version"], "selector-v1");
        assert_eq!(row["recommendation"]["admit"], true);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn selection_decisions_are_tenant_scoped(pool: PgPool) {
        let company_id = company(&pool).await;
        seed_decision(&pool, company_id, 42).await;
        // A second company sees none of the first's decisions.
        let other = company(&pool).await;
        assert!(selection_decision_rows(&pool, other)
            .await
            .expect("foreign rows")
            .is_empty());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn claim_handoffs_project_decision_to_operation(pool: PgPool) {
        let company_id = company(&pool).await;
        let (decision_id, task_id, receipt_id) = seed_decision(&pool, company_id, 91).await;
        // The decision is claimed into a bead-outbox operation.
        let operation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_operations
                 (company_id, bead_id, task_id, operation, idempotency_key,
                  request_hash, status, receipt_id, created_by)
               VALUES ($1, 'bead-1', $2, 'claim', 'op-idem-1', 'hash-1', 'prepared', $3, 'selector')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(receipt_id)
        .fetch_one(&pool)
        .await
        .expect("operation");
        let attempt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_bead_outbox_attempts(
                   operation_id,attempt_number,execution_key,executor_identity,
                   executor_version,expected_before,expected_after
               ) VALUES($1,1,'handoff-execution','test','test','open','in_progress')
               RETURNING id"#,
        )
        .bind(operation_id)
        .fetch_one(&pool)
        .await
        .expect("attempt");
        sqlx::query("UPDATE company_bead_outbox_operations SET status='executing' WHERE id=$1")
            .bind(operation_id)
            .execute(&pool)
            .await
            .expect("executing operation");
        sqlx::query(
            r#"INSERT INTO company_bead_outbox_attempt_results(
                   attempt_id,resolution_hash,classification,external_status,detail
               ) VALUES(
                   $1,repeat('0',64),'applied','in_progress',
                   '{"schema":"company_os.bead_outbox_observation.v1","classification":"applied","external_status":"in_progress"}'::jsonb
               )"#,
        )
        .bind(attempt_id)
        .execute(&pool)
        .await
        .expect("attempt result");
        sqlx::query(
            r#"UPDATE company_bead_outbox_operations
               SET status='applied',
                   external_observation='{"schema":"company_os.bead_outbox_observation.v1","classification":"applied","external_status":"in_progress"}'::jsonb,
                   resolution_hash=repeat('0',64)
               WHERE id=$1"#,
        )
        .bind(operation_id)
        .execute(&pool)
        .await
        .expect("applied operation");
        sqlx::query(
            "INSERT INTO company_flywheel_claim_handoffs (decision_id, company_id, operation_id)
             VALUES ($1, $2, $3)",
        )
        .bind(decision_id)
        .bind(company_id)
        .bind(operation_id)
        .execute(&pool)
        .await
        .expect("handoff");

        let rows = claim_handoff_rows(&pool, company_id).await.expect("rows");
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        // The operator sees the candidate -> claim -> outcome bridge.
        assert_eq!(
            row["decision_id"].as_str().unwrap(),
            decision_id.to_string()
        );
        assert_eq!(
            row["operation_id"].as_str().unwrap(),
            operation_id.to_string()
        );
        assert_eq!(row["score"], 91);
        assert_eq!(row["operation"], "claim");
        assert_eq!(row["operation_status"], "applied");

        // Tenant isolation: another company sees none of these handoffs.
        let other = company(&pool).await;
        assert!(claim_handoff_rows(&pool, other)
            .await
            .expect("foreign rows")
            .is_empty());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn memory_evidence_projects_summaries_and_freshness(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Evidence task', 1) RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("task");
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id)
               VALUES ($1, 'selector', 'flywheel_evidence', 'task', $2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("receipt");
        // A fresh snapshot and an expired one (both within the capture window).
        sqlx::query(
            r#"INSERT INTO company_flywheel_bead_evidence
                 (company_id, bead_id, task_id, snapshot_digest, captured_at, expires_at,
                  gate_summary, capacity_summary, source_revision, recorded_by, receipt_id)
               VALUES
                 ($1, 'bead-fresh', $2, $3, now(), now() + interval '1 hour',
                  '{"passed":3,"failed":0}'::jsonb, '{"slots":2}'::jsonb, 'rev-1', 'selector', $4),
                 ($1, 'bead-stale', $2, $3, now() - interval '2 hours', now() - interval '1 hour',
                  '{"passed":1,"failed":1}'::jsonb, '{"slots":0}'::jsonb, 'rev-1', 'selector', $4)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind("0".repeat(64))
        .bind(receipt_id)
        .execute(&pool)
        .await
        .expect("evidence");

        let rows = bead_evidence_rows(&pool, company_id).await.expect("rows");
        assert_eq!(rows.len(), 2);
        let by_bead: std::collections::HashMap<String, &serde_json::Value> = rows
            .iter()
            .map(|row| (row["bead_id"].as_str().unwrap().to_string(), row))
            .collect();
        // The operator sees the gate/capacity summaries and an explicit freshness
        // flag distinguishing live from expired evidence.
        let fresh = by_bead["bead-fresh"];
        assert_eq!(fresh["stale"], false);
        assert_eq!(fresh["gate_summary"]["passed"], 3);
        assert_eq!(fresh["capacity_summary"]["slots"], 2);
        assert_eq!(fresh["snapshot_digest"].as_str().unwrap().len(), 64);
        assert_eq!(by_bead["bead-stale"]["stale"], true);

        // Tenant isolation.
        let other = company(&pool).await;
        assert!(bead_evidence_rows(&pool, other)
            .await
            .expect("foreign rows")
            .is_empty());
    }
}

#[cfg(test)]
mod override_tests {
    use super::{effective_override_rows, held_task_ids, override_ledger_rows};
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Override Co', '/tmp/override', '{}')
               RETURNING id"#,
        )
        .bind(format!("override-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn task(pool: &PgPool, company_id: Uuid, number: i32) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'Candidate', $2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(number)
        .fetch_one(pool)
        .await
        .expect("task")
    }

    async fn receipt(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id)
               VALUES ($1, 'operator', 'authored_admission_override_applied', 'task', $2)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(pool)
        .await
        .expect("receipt")
    }

    /// Records one ledger action exactly as the handlers do: a governance
    /// receipt and the override row it backs.
    async fn record(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        action: &str,
        supersedes: Option<Uuid>,
    ) -> Uuid {
        let receipt_id = receipt(pool, company_id, task_id).await;
        sqlx::query_scalar(
            r#"INSERT INTO company_flywheel_admission_overrides
                 (company_id, task_id, action, supersedes_id, reason, actor, receipt_id)
               VALUES ($1, $2, $3, $4, 'operator decision under test', 'owner', $5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(action)
        .bind(supersedes)
        .bind(receipt_id)
        .fetch_one(pool)
        .await
        .expect("override row")
    }

    async fn record_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        company_id: Uuid,
        task_id: Uuid,
        action: &str,
        supersedes: Option<Uuid>,
    ) -> Uuid {
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id)
               VALUES ($1, 'operator', 'authored_admission_override_applied', 'task', $2)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&mut **tx)
        .await
        .expect("transactional receipt");
        sqlx::query_scalar(
            r#"INSERT INTO company_flywheel_admission_overrides
                 (company_id, task_id, action, supersedes_id, reason, actor, receipt_id)
               VALUES ($1, $2, $3, $4, 'forced interleaving', 'owner', $5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(action)
        .bind(supersedes)
        .bind(receipt_id)
        .fetch_one(&mut **tx)
        .await
        .expect("transactional override")
    }

    async fn wait_for_database_clock_after(pool: &PgPool, instant: chrono::DateTime<chrono::Utc>) {
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                let current: chrono::DateTime<chrono::Utc> =
                    sqlx::query_scalar("SELECT clock_timestamp()")
                        .fetch_one(pool)
                        .await
                        .expect("database clock");
                if current > instant {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("database clock must advance");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn hold_then_release_derives_effective_state(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;

        let hold_id = record(&pool, company_id, task_id, "hold", None).await;
        assert!(
            held_task_ids(&pool, company_id)
                .await
                .expect("held")
                .contains(&task_id),
            "a hold withholds the candidate from admission"
        );
        let effective = effective_override_rows(&pool, company_id)
            .await
            .expect("rows");
        assert_eq!(effective.len(), 1);
        assert_eq!(effective[0]["action"], "hold");
        assert_eq!(effective[0]["id"].as_str().unwrap(), hold_id.to_string());
        // The receipt travels with the projection: an override is never
        // presented without the evidence backing it.
        assert!(effective[0]["receipt_id"].is_string());
        assert_eq!(effective[0]["actor"], "owner");

        // A release is a forward decision that clears the hold.
        record(&pool, company_id, task_id, "release", None).await;
        assert!(
            !held_task_ids(&pool, company_id)
                .await
                .expect("held")
                .contains(&task_id),
            "a release clears the operator hold"
        );
        let effective = effective_override_rows(&pool, company_id)
            .await
            .expect("rows");
        assert_eq!(effective.len(), 1, "one effective override per task");
        assert_eq!(effective[0]["action"], "release");

        // The ledger keeps both actions; nothing is overwritten.
        let ledger = override_ledger_rows(&pool, company_id)
            .await
            .expect("ledger");
        assert_eq!(ledger.len(), 2);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rollback_restores_the_state_before_the_override(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;

        record(&pool, company_id, task_id, "hold", None).await;
        let release_id = record(&pool, company_id, task_id, "release", None).await;
        assert!(!held_task_ids(&pool, company_id)
            .await
            .expect("held")
            .contains(&task_id));

        // Rolling back the release reverts to the state the hold established --
        // the derivation walks back to the latest action still standing.
        record(&pool, company_id, task_id, "rollback", Some(release_id)).await;
        assert!(
            held_task_ids(&pool, company_id)
                .await
                .expect("held")
                .contains(&task_id),
            "reverting the release restores the hold that preceded it"
        );
        let effective = effective_override_rows(&pool, company_id)
            .await
            .expect("rows");
        assert_eq!(effective.len(), 1);
        assert_eq!(effective[0]["action"], "hold");

        // The reverted action is retained in the ledger with its rollback.
        let ledger = override_ledger_rows(&pool, company_id)
            .await
            .expect("ledger");
        assert_eq!(ledger.len(), 3);
        let rollback = ledger
            .iter()
            .find(|entry| entry["action"] == "rollback")
            .expect("rollback entry");
        assert_eq!(
            rollback["supersedes_id"].as_str().unwrap(),
            release_id.to_string(),
            "a rollback names the action it reverts"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn task_lock_order_not_transaction_start_time_determines_effective_override(
        pool: PgPool,
    ) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        record(&pool, company_id, task_id, "hold", None).await;

        let mut earlier_started = pool.begin().await.expect("earlier transaction");
        let earlier_started_at: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT transaction_timestamp()")
                .fetch_one(&mut *earlier_started)
                .await
                .expect("earlier transaction timestamp");
        wait_for_database_clock_after(&pool, earlier_started_at).await;
        let mut later_started = pool.begin().await.expect("later transaction");
        let later_started_at: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT transaction_timestamp()")
                .fetch_one(&mut *later_started)
                .await
                .expect("later transaction timestamp");
        assert!(later_started_at > earlier_started_at);

        sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *later_started)
            .await
            .expect("later transaction acquires the task lock first");
        let release_id = record_tx(&mut later_started, company_id, task_id, "release", None).await;
        later_started.commit().await.expect("release commits");

        sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *earlier_started)
            .await
            .expect("earlier transaction acquires the task lock second");
        let hold_id = record_tx(&mut earlier_started, company_id, task_id, "hold", None).await;
        earlier_started.commit().await.expect("hold commits");

        let (release_created_at, hold_created_at): (
            chrono::DateTime<chrono::Utc>,
            chrono::DateTime<chrono::Utc>,
        ) = sqlx::query_as(
            "SELECT release.created_at,hold.created_at
               FROM company_flywheel_admission_overrides release,
                    company_flywheel_admission_overrides hold
              WHERE release.id=$1 AND hold.id=$2",
        )
        .bind(release_id)
        .bind(hold_id)
        .fetch_one(&pool)
        .await
        .expect("interleaved timestamps");
        assert!(
            hold_created_at < release_created_at,
            "transaction timestamps intentionally disagree with causal task-lock order"
        );
        let (release_sequence, hold_sequence): (i64, i64) = sqlx::query_as(
            "SELECT release.ledger_sequence,hold.ledger_sequence
               FROM company_flywheel_admission_overrides release,
                    company_flywheel_admission_overrides hold
              WHERE release.id=$1 AND hold.id=$2",
        )
        .bind(release_id)
        .bind(hold_id)
        .fetch_one(&pool)
        .await
        .expect("interleaved ledger sequence");
        assert!(
            hold_sequence > release_sequence,
            "the INSERT after the second task-lock acquisition is causally newer"
        );
        let effective = effective_override_rows(&pool, company_id)
            .await
            .expect("effective override");
        assert_eq!(effective[0]["id"], hold_id.to_string());
        assert_eq!(effective[0]["action"], "hold");

        // The same rule applies to a rollback begun before, but serialized
        // after, the release it corrects.
        let mut earlier_rollback = pool.begin().await.expect("earlier rollback transaction");
        let earlier_rollback_started_at: chrono::DateTime<chrono::Utc> =
            sqlx::query_scalar("SELECT transaction_timestamp()")
                .fetch_one(&mut *earlier_rollback)
                .await
                .expect("earlier rollback timestamp");
        wait_for_database_clock_after(&pool, earlier_rollback_started_at).await;
        let mut later_release = pool.begin().await.expect("later release transaction");
        sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *later_release)
            .await
            .expect("later release acquires task lock first");
        let second_release =
            record_tx(&mut later_release, company_id, task_id, "release", None).await;
        later_release
            .commit()
            .await
            .expect("second release commits");

        sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *earlier_rollback)
            .await
            .expect("earlier rollback acquires task lock second");
        let rollback_id = record_tx(
            &mut earlier_rollback,
            company_id,
            task_id,
            "rollback",
            Some(second_release),
        )
        .await;
        earlier_rollback.commit().await.expect("rollback commits");
        let (release_sequence, rollback_sequence): (i64, i64) = sqlx::query_as(
            "SELECT release.ledger_sequence,rollback.ledger_sequence
               FROM company_flywheel_admission_overrides release,
                    company_flywheel_admission_overrides rollback
              WHERE release.id=$1 AND rollback.id=$2",
        )
        .bind(second_release)
        .bind(rollback_id)
        .fetch_one(&pool)
        .await
        .expect("rollback ledger sequence");
        assert!(rollback_sequence > release_sequence);
        let restored = effective_override_rows(&pool, company_id)
            .await
            .expect("rollback effective override");
        assert_eq!(restored[0]["id"], hold_id.to_string());
        assert_eq!(restored[0]["action"], "hold");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_override_can_be_rolled_back_only_once(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let hold_id = record(&pool, company_id, task_id, "hold", None).await;
        record(&pool, company_id, task_id, "rollback", Some(hold_id)).await;

        // Two operators must not both "undo" the same hold and leave an
        // ambiguous effective state.
        let receipt_id = receipt(&pool, company_id, task_id).await;
        let second = sqlx::query(
            r#"INSERT INTO company_flywheel_admission_overrides
                 (company_id, task_id, action, supersedes_id, reason, actor, receipt_id)
               VALUES ($1, $2, 'rollback', $3, 'double undo', 'owner', $4)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(hold_id)
        .bind(receipt_id)
        .execute(&pool)
        .await;
        assert!(second.is_err(), "an override is revertible at most once");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_rollback_cannot_itself_be_rolled_back(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let hold_id = record(&pool, company_id, task_id, "hold", None).await;
        let rollback_id = record(&pool, company_id, task_id, "rollback", Some(hold_id)).await;

        let receipt_id = receipt(&pool, company_id, task_id).await;
        let chained = sqlx::query(
            r#"INSERT INTO company_flywheel_admission_overrides
                 (company_id, task_id, action, supersedes_id, reason, actor, receipt_id)
               VALUES ($1, $2, 'rollback', $3, 'undo the undo', 'owner', $4)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(rollback_id)
        .bind(receipt_id)
        .execute(&pool)
        .await;
        assert!(
            chained.is_err(),
            "chained rollbacks would make the derived state unreadable"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_override_ledger_is_append_only(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let hold_id = record(&pool, company_id, task_id, "hold", None).await;

        let updated = sqlx::query(
            "UPDATE company_flywheel_admission_overrides SET action='release' WHERE id=$1",
        )
        .bind(hold_id)
        .execute(&pool)
        .await;
        assert!(updated.is_err(), "an operator action is never rewritten");

        let deleted = sqlx::query("DELETE FROM company_flywheel_admission_overrides WHERE id=$1")
            .bind(hold_id)
            .execute(&pool)
            .await;
        assert!(deleted.is_err(), "an operator action is never erased");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn overrides_are_tenant_scoped(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let hold_id = record(&pool, company_id, task_id, "hold", None).await;

        let other = company(&pool).await;
        assert!(effective_override_rows(&pool, other)
            .await
            .expect("foreign effective")
            .is_empty());
        assert!(override_ledger_rows(&pool, other)
            .await
            .expect("foreign ledger")
            .is_empty());
        assert!(held_task_ids(&pool, other)
            .await
            .expect("foreign holds")
            .is_empty());

        // A rollback may not reach across the tenant boundary to revert
        // another company's override.
        let other_task = task(&pool, other, 1).await;
        let receipt_id = receipt(&pool, other, other_task).await;
        let cross_tenant = sqlx::query(
            r#"INSERT INTO company_flywheel_admission_overrides
                 (company_id, task_id, action, supersedes_id, reason, actor, receipt_id)
               VALUES ($1, $2, 'rollback', $3, 'cross tenant undo', 'owner', $4)"#,
        )
        .bind(other)
        .bind(other_task)
        .bind(hold_id)
        .bind(receipt_id)
        .execute(&pool)
        .await;
        assert!(
            cross_tenant.is_err(),
            "a rollback target must belong to the same company"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_receipt_backed_action_must_state_a_reason(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let receipt_id = receipt(&pool, company_id, task_id).await;

        let blank = sqlx::query(
            r#"INSERT INTO company_flywheel_admission_overrides
                 (company_id, task_id, action, reason, actor, receipt_id)
               VALUES ($1, $2, 'hold', '   ', 'owner', $3)"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(receipt_id)
        .execute(&pool)
        .await;
        assert!(blank.is_err(), "an override must say why it was applied");
    }

    // ---- Handler-level authority and receipt tests ----------------------
    // Acceptance: every admission mutation is authenticated and receipt-backed,
    // and viewing or claiming never grants authority.

    use super::super::work_package_governance::{hash_principal_token, PRINCIPAL_TOKEN_HEADER};
    use super::{apply_override, rollback_override, OverrideBody, OverrideRollbackBody};
    use crate::console::ConsoleState;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::Json;

    /// Seeds an agent with a principal token and returns the headers that
    /// authenticate as it.
    async fn principal(
        pool: &PgPool,
        company_id: Uuid,
        name: &str,
        role: &str,
        token: &str,
    ) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,$2,$3,'active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .bind(role)
        .fetch_one(pool)
        .await
        .expect("agent");
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id)
             VALUES ($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(hash_principal_token(token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("principal token");
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        headers
    }

    fn state(pool: PgPool) -> ConsoleState {
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-admission-override"),
            Some(pool),
        )
    }

    fn hold_body(task_id: Uuid) -> OverrideBody {
        OverrideBody {
            task_id,
            directive: "hold".into(),
            reason: "pausing parallel admission pending review".into(),
            actor: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_authenticated_worker_cannot_override_admission(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "worker",
            "worker",
            "hsm_pt_override_worker",
        )
        .await;

        let error = apply_override(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(hold_body(task_id)),
        )
        .await
        .expect_err("a worker principal must not hold admission");
        assert_eq!(error.0, StatusCode::FORBIDDEN);

        // The refusal leaves no ledger row and no receipt behind.
        assert!(held_task_ids(&pool, company_id)
            .await
            .expect("held")
            .is_empty());
        assert!(override_ledger_rows(&pool, company_id)
            .await
            .expect("ledger")
            .is_empty());
    }

    /// Review finding AG-3: `role` on a model-backed agent is a job title, not
    /// authority. An authenticated agent wired to an adapter whose role reads
    /// `admin` is refused exactly like a worker.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_override_admission(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "model-admin",
            "admin",
            "hsm_pt_override_model_admin",
        )
        .await;
        sqlx::query(
            "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("wire the admin-titled agent to a model adapter");

        let error = apply_override(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(hold_body(task_id)),
        )
        .await
        .expect_err("a model-backed agent carries no admin authority");
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert!(override_ledger_rows(&pool, company_id)
            .await
            .expect("ledger")
            .is_empty());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_owner_hold_is_receipt_backed_and_withholds_the_candidate(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(&pool, company_id, "owner", "owner", "hsm_pt_override_owner").await;

        let response = apply_override(
            State(state(pool.clone())),
            Path(company_id),
            headers.clone(),
            Json(hold_body(task_id)),
        )
        .await
        .expect("owner may hold admission")
        .0;
        assert_eq!(response["action"], "hold");
        assert_eq!(response["held"], true);

        // The receipt exists, is in the reserved authored_* namespace, and
        // carries the operator's stated reason.
        let receipt_id = Uuid::parse_str(response["receiptId"].as_str().unwrap()).unwrap();
        let (action, payload): (String, serde_json::Value) = sqlx::query_as(
            "SELECT action, payload FROM governance_events WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(receipt_id)
        .fetch_one(&pool)
        .await
        .expect("receipt row");
        assert_eq!(action, "authored_admission_override_applied");
        assert_eq!(
            payload["reason"],
            "pausing parallel admission pending review"
        );
        assert_eq!(payload["taskId"].as_str().unwrap(), task_id.to_string());

        // The ledger row is bound to that receipt, and the candidate is held.
        let effective = effective_override_rows(&pool, company_id)
            .await
            .expect("rows");
        assert_eq!(
            effective[0]["receipt_id"].as_str().unwrap(),
            receipt_id.to_string()
        );
        assert!(held_task_ids(&pool, company_id)
            .await
            .expect("held")
            .contains(&task_id));

        // A second hold on the same task is refused rather than duplicated.
        let duplicate = apply_override(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(hold_body(task_id)),
        )
        .await
        .expect_err("a duplicate hold is refused");
        assert_eq!(duplicate.0, StatusCode::CONFLICT);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn admission_task_lock_serializes_a_concurrent_operator_hold(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "owner",
            "owner",
            "hsm_pt_override_admission_race",
        )
        .await;

        let mut admission_tx = pool.begin().await.expect("admission transaction");
        let admitted = crate::company_os::task_admission::check_task_readiness_tx(
            &mut admission_tx,
            company_id,
            task_id,
            "worker-a",
        )
        .await
        .expect("admission query");
        assert_eq!(
            admitted,
            Ok(crate::company_os::task_admission::TaskAdmissionKind::Fresh)
        );

        let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *admission_tx)
            .await
            .expect("admission backend pid");
        let contender_name = format!("hsm-override-lock-{}", Uuid::new_v4());
        let contender_options = pool
            .connect_options()
            .as_ref()
            .clone()
            .application_name(&contender_name);
        let hold_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_with(contender_options)
            .await
            .expect("hold contender pool");
        let contender_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&hold_pool)
            .await
            .expect("hold backend pid");
        let hold = tokio::spawn(async move {
            apply_override(
                State(state(hold_pool.clone())),
                Path(company_id),
                headers,
                Json(hold_body(task_id)),
            )
            .await
        });
        let waiting_query = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let evidence: Option<String> = sqlx::query_scalar(
                    r#"SELECT activity.query
                         FROM pg_stat_activity activity
                        WHERE activity.pid=$1
                          AND activity.wait_event_type='Lock'
                          AND $2=ANY(pg_blocking_pids(activity.pid))"#,
                )
                .bind(contender_pid)
                .bind(blocker_pid)
                .fetch_optional(&pool)
                .await
                .expect("inspect lock wait");
                if let Some(query) = evidence {
                    break query;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("hold backend must be blocked by admission backend");
        assert!(
            waiting_query.contains("FROM tasks") && waiting_query.contains("FOR UPDATE"),
            "the waiting backend must be executing the task-row lock query: {waiting_query}"
        );

        admission_tx.commit().await.expect("finish prior admission");
        let _ = hold
            .await
            .expect("hold task")
            .expect("hold after admission");

        let mut retry_tx = pool.begin().await.expect("retry transaction");
        let retry = crate::company_os::task_admission::check_task_readiness_tx(
            &mut retry_tx,
            company_id,
            task_id,
            "worker-b",
        )
        .await
        .expect("retry admission");
        assert_eq!(
            retry,
            Err(crate::company_os::task_admission::TaskAdmissionRefusal::OperatorHeld),
            "once the waiting hold commits there is no post-hold admission"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn override_mutation_completes_with_one_database_connection(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "owner",
            "owner",
            "hsm_pt_override_single_connection",
        )
        .await;
        let single_connection_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_secs(1))
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .expect("single-connection pool");

        let _response = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            apply_override(
                State(state(single_connection_pool)),
                Path(company_id),
                headers,
                Json(hold_body(task_id)),
            ),
        )
        .await
        .expect("override must not wait for a second connection")
        .expect("single-connection hold");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn releasing_a_candidate_that_is_not_held_is_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "owner",
            "owner",
            "hsm_pt_override_release",
        )
        .await;

        let error = apply_override(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(OverrideBody {
                task_id,
                directive: "release".into(),
                reason: "nothing to release".into(),
                actor: None,
            }),
        )
        .await
        .expect_err("a no-op release must not enter the ledger");
        assert_eq!(error.0, StatusCode::CONFLICT);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rollback_is_authenticated_and_reverts_the_hold(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "owner",
            "owner",
            "hsm_pt_override_rollback",
        )
        .await;

        let applied = apply_override(
            State(state(pool.clone())),
            Path(company_id),
            headers.clone(),
            Json(hold_body(task_id)),
        )
        .await
        .expect("hold")
        .0;
        let override_id = Uuid::parse_str(applied["overrideId"].as_str().unwrap()).unwrap();

        // A worker cannot undo an owner's override either.
        let worker = principal(
            &pool,
            company_id,
            "worker",
            "worker",
            "hsm_pt_rollback_worker",
        )
        .await;
        let denied = rollback_override(
            State(state(pool.clone())),
            Path(company_id),
            worker,
            Json(OverrideRollbackBody {
                override_id,
                reason: "worker attempts an undo".into(),
                actor: None,
            }),
        )
        .await
        .expect_err("rollback demands owner/admin authority");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);
        assert!(held_task_ids(&pool, company_id)
            .await
            .expect("held")
            .contains(&task_id));

        let reverted = rollback_override(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(OverrideRollbackBody {
                override_id,
                reason: "the hold was applied to the wrong candidate".into(),
                actor: None,
            }),
        )
        .await
        .expect("owner may roll back")
        .0;
        assert_eq!(
            reverted["held"], false,
            "the rollback released the candidate"
        );
        assert_eq!(
            reverted["revertedOverrideId"].as_str().unwrap(),
            override_id.to_string()
        );

        let rollback_receipt = Uuid::parse_str(reverted["receiptId"].as_str().unwrap()).unwrap();
        let action: String = sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(rollback_receipt)
        .fetch_one(&pool)
        .await
        .expect("rollback receipt");
        assert_eq!(action, "authored_admission_override_rolled_back");

        // Both the original hold and its rollback survive in the ledger.
        assert_eq!(
            override_ledger_rows(&pool, company_id)
                .await
                .expect("ledger")
                .len(),
            2
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_rollback_cannot_reach_across_companies(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let hold_id = record(&pool, company_id, task_id, "hold", None).await;

        // A different company's owner names the first company's override.
        let other = company(&pool).await;
        let headers = principal(&pool, other, "owner", "owner", "hsm_pt_override_cross").await;
        let error = rollback_override(
            State(state(pool.clone())),
            Path(other),
            headers,
            Json(OverrideRollbackBody {
                override_id: hold_id,
                reason: "reaching across the tenant boundary".into(),
                actor: None,
            }),
        )
        .await
        .expect_err("an override id from another company must read as absent");
        // Reported as an unknown id, not a server error: the boundary is a
        // lookup rule, not a crash.
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert!(
            held_task_ids(&pool, company_id)
                .await
                .expect("held")
                .contains(&task_id),
            "the original company's hold stands"
        );
    }

    fn kill_switch_body() -> super::LlmGatewayPolicyBody {
        super::LlmGatewayPolicyBody {
            llm_kill_switch: true,
            daily_spend_cap_usd: Some(10.0),
            monthly_spend_cap_usd: None,
            max_thread_turns: None,
            max_completion_tokens_per_run: None,
            reason: "stop all model calls while the invoice incident is reviewed".into(),
            actor: None,
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_worker_cannot_set_the_model_gateway_policy(pool: PgPool) {
        let company_id = company(&pool).await;
        let headers = principal(
            &pool,
            company_id,
            "worker",
            "worker",
            "hsm_pt_gateway_worker",
        )
        .await;
        let error = super::put_llm_gateway_policy(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(kill_switch_body()),
        )
        .await
        .expect_err("a worker principal must not change the gateway policy");
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_llm_gateway_policy WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(rows, 0, "a refused write leaves no policy row");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_owner_sets_the_llm_kill_switch_with_a_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let headers = principal(&pool, company_id, "owner", "owner", "hsm_pt_gateway_owner").await;
        let response = super::put_llm_gateway_policy(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(kill_switch_body()),
        )
        .await
        .expect("owner may set the gateway policy")
        .0;
        assert_eq!(response["policy"]["llmKillSwitch"], true);
        assert_eq!(response["policy"]["dailySpendCapUsd"], 10.0);

        let (kill_switch, key_mode): (bool, String) = sqlx::query_as(
            "SELECT llm_kill_switch, openrouter_key_mode FROM company_llm_gateway_policy WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("policy row");
        assert!(
            kill_switch,
            "the gateway reads this column on every run admission"
        );
        assert_eq!(
            key_mode, "platform",
            "the writer never changes the key mode"
        );

        let receipt_id = Uuid::parse_str(response["receiptId"].as_str().unwrap()).unwrap();
        let (action, payload): (String, serde_json::Value) = sqlx::query_as(
            "SELECT action, payload FROM governance_events WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(receipt_id)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(action, "authored_llm_gateway_policy_configured");
        assert_eq!(payload["before"], serde_json::Value::Null);
        assert_eq!(payload["after"]["llmKillSwitch"], true);
        assert_eq!(
            payload["reason"],
            "stop all model calls while the invoice incident is reviewed"
        );
    }

    /// Review finding L1: the kill switch must reach live runs on every lane,
    /// and must not rewrite history on finished ones.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn engaging_the_kill_switch_cancels_live_runs_and_spares_finished_ones(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id, 1).await;
        let headers = principal(
            &pool,
            company_id,
            "owner",
            "owner",
            "hsm_pt_kill_switch_owner",
        )
        .await;
        sqlx::query(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'codex','worker','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("policy agent");
        let worker_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
               VALUES($1,$2,'running','claude','{"task_lifecycle_authority":"none"}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("live worker run");
        let chat_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_system,status,meta) VALUES($1,'operator-chat','running','{}') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("live chat run");
        let finished_run: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta,finished_at)
               VALUES($1,$2,'success','claude','{"task_lifecycle_authority":"none"}'::jsonb,now())
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("finished run");

        let response = super::confirm_policy(
            State(state(pool.clone())),
            Path(company_id),
            headers,
            Json(super::PolicyBody {
                agent_ref: "codex".into(),
                autonomy_enabled: true,
                kill_switch: true,
                max_concurrent_runs: 2,
                daily_budget_cents: 1_000,
                agent_monthly_budget_cents: 1_000,
                max_active_tasks_per_agent: None,
                actor: None,
            }),
        )
        .await
        .expect("owner engages the kill switch")
        .0;
        let mut expected = vec![worker_run, chat_run];
        expected.sort_unstable();
        assert_eq!(response["cancelledRunIds"], serde_json::json!(expected));

        let flags: Vec<(Uuid, bool)> = sqlx::query_as(
            "SELECT id, cancel_requested_at IS NOT NULL FROM agent_runs WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .expect("cancel flags");
        for (run_id, requested) in flags {
            assert_eq!(
                requested,
                run_id != finished_run,
                "run {run_id}: live runs are stamped, the finished run is not"
            );
        }
        let receipt_id = Uuid::parse_str(response["receiptId"].as_str().unwrap()).unwrap();
        let payload: serde_json::Value = sqlx::query_scalar(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(receipt_id)
        .fetch_one(&pool)
        .await
        .expect("policy receipt");
        assert_eq!(payload["cancelledRunIds"], serde_json::json!(expected));
    }
}
