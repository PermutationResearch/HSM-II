//! Governed admission and immutable receipts for agent-harness tool hooks.
//!
//! The harness reports deterministic effect metadata; authority remains here:
//! the central mutation middleware authenticates the principal/delegation, and
//! these handlers revalidate that authority alongside the task lease, budget,
//! verifier evidence, and append-only governance event.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use sqlx::Row;
use uuid::Uuid;

use company_os_core::ack::AckLevel;
use company_os_core::escalation::{
    EscalationEnvelope, EscalationReason, EscalationScope, EscalationSource, RequestedAuthority,
};

use crate::console::ConsoleState;

use super::http_api::{
    lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
};
use super::no_db;
use super::work_package_governance::SCOPE_TOOLS;

type ApiError = (StatusCode, Json<Value>);

const ADMISSION_SCHEMA: &str = "hsm.company_os.agent_hook.admission.v1";
const RECEIPT_SCHEMA: &str = "hsm.company_os.agent_hook.receipt.v1";
const ADMISSION_TTL_SECONDS: i64 = 30;
/// Extra lookback the receipt handler grants beyond the admission's
/// advertised `expires_at` (`ADMISSION_TTL_SECONDS`), to absorb request
/// latency and clock skew between the admission response reaching the
/// harness and its receipt POST landing here. A tool whose run outlives the
/// combined window still cannot record a receipt and is refused as
/// `agent_tool_unadmitted_result_refused`; widening that window for
/// long-running tools is a product decision, not fixed by this buffer.
const RECEIPT_LOOKBACK_GRACE_SECONDS: i64 = 30;
const MAX_CALL_ID: usize = 256;
const MAX_TOOL_NAME: usize = 128;
const MAX_OPAQUE_ID: usize = 256;
const CONTEXT_RESET_SCHEMA: &str = "hsm.company_os.agent_hook.context_reset.v1";
const STATE_READBACK_SCHEMA: &str = "hsm.company_os.agent_hook.state_readback.v1";
/// Admission refusal while a reported context wipe has no readback after it.
const STATE_READBACK_REQUIRED: &str = "state_readback_required";
/// Wipes a harness can report. `startup` is absent on purpose: a fresh
/// session has nothing to have lost.
const CONTEXT_RESET_SOURCES: &[&str] = &["compact", "resume", "clear"];

fn state_readback_path(company_id: Uuid) -> String {
    format!("/api/company/companies/{company_id}/agent-hooks/state-readback")
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ToolEffect {
    mutating: bool,
    cost_incurring: bool,
    vcs: bool,
    high_stakes: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmissionBody {
    schema: String,
    company_id: Uuid,
    task_id: Uuid,
    #[serde(default)]
    task_lease_id: Option<String>,
    call_id: String,
    tool_name: String,
    effect: ToolEffect,
    input_digest: String,
    #[serde(default)]
    input_summary: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptBody {
    schema: String,
    company_id: Uuid,
    task_id: Uuid,
    #[serde(default)]
    task_lease_id: Option<String>,
    call_id: String,
    tool_name: String,
    effect: ToolEffect,
    input_digest: String,
    outcome: String,
    result_digest: String,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextResetBody {
    schema: String,
    company_id: Uuid,
    task_id: Uuid,
    source: String,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateReadbackBody {
    schema: String,
    company_id: Uuid,
    task_id: Uuid,
    #[serde(default)]
    session_id: Option<String>,
}

#[derive(Debug)]
struct LiveTaskLease {
    state: String,
    requires_human: bool,
    checked_out_by: Option<String>,
    checked_out_until: Option<chrono::DateTime<Utc>>,
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": message.into()})),
    )
}

fn conflict(message: impl Into<String>) -> ApiError {
    (StatusCode::CONFLICT, Json(json!({"error": message.into()})))
}

fn internal(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(target: "hsm.company_os.agent_hooks", context, error = %error);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": "agent hook governance unavailable"})),
    )
}

fn bounded(value: &str, max: usize) -> bool {
    let len = value.len();
    len > 0 && len <= max && !value.chars().any(char::is_control)
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_common(
    schema: &str,
    expected_schema: &str,
    company_id: Uuid,
    path_company_id: Uuid,
    task_lease_id: Option<&str>,
    call_id: &str,
    tool_name: &str,
    input_digest: &str,
    session_id: Option<&str>,
) -> Result<(), ApiError> {
    if schema != expected_schema {
        return Err(bad_request("unsupported agent-hook schema"));
    }
    if company_id != path_company_id {
        return Err(bad_request("body company_id must match path"));
    }
    if !bounded(call_id, MAX_CALL_ID) {
        return Err(bad_request("call_id must contain 1 to 256 safe characters"));
    }
    if !bounded(tool_name, MAX_TOOL_NAME) {
        return Err(bad_request(
            "tool_name must contain 1 to 128 safe characters",
        ));
    }
    if !valid_digest(input_digest) {
        return Err(bad_request("input_digest must be sha256:<64 hex>"));
    }
    for (name, value) in [("task_lease_id", task_lease_id), ("session_id", session_id)] {
        if value.is_some_and(|item| !bounded(item, MAX_OPAQUE_ID)) {
            return Err(bad_request(format!(
                "{name} must contain at most 256 safe characters"
            )));
        }
    }
    Ok(())
}

async fn insert_agent_hook_event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    task_id: Uuid,
    payload: Value,
    decision: &str,
    severity: &str,
) -> Result<Uuid, ApiError> {
    sqlx::query_scalar(
        r#"INSERT INTO governance_events
              (company_id,actor,action,subject_type,subject_id,payload,decision,severity,origin)
           VALUES($1,$2,$3,'task',$4,$5,$6,$7,'external')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(task_id.to_string())
    .bind(payload)
    .bind(decision)
    .bind(severity)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| internal("insert agent hook governance event", error))
}

/// A separate human's approval of one exact high-stakes call, claimed for a
/// single admission.
struct ClaimedVerifier {
    approval_request_id: Uuid,
    decided_by: String,
}

/// Lock and consume the live approval for this exact call, decided by someone
/// other than `actor`. The approval is one-shot: once claimed it is no longer
/// `approved`, so a repeated or concurrent admission of the same call cannot
/// reuse it. The caller links the consumption to its admission receipt with
/// [`link_verifier_receipt_tx`] and commits both together.
#[allow(clippy::too_many_arguments)]
async fn claim_high_stakes_verifier_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    call_id: &str,
    tool_name: &str,
    input_digest: &str,
    expected_effect: &Value,
    actor: &str,
) -> Result<Option<ClaimedVerifier>, sqlx::Error> {
    // Match the approval to this exact call, not just its call_id: a call_id
    // is client-chosen and reusable, so without pinning
    // tool_name/input_digest/effect an approval granted for one benign input
    // would admit any other high-stakes tool/input under the same call_id.
    let row = sqlx::query(
        r#"SELECT id,decided_by FROM company_approval_requests
           WHERE company_id=$1 AND action_type='agent_tool_call'
             AND subject_type='task' AND subject_id=$2
             AND request_payload->>'call_id'=$3
             AND request_payload->>'tool_name'=$4
             AND request_payload->>'input_digest'=$5
             AND request_payload->'effect'=$6
             AND status='approved' AND decided_at IS NOT NULL
             AND (expires_at IS NULL OR expires_at>clock_timestamp())
             AND decided_by IS NOT NULL AND lower(btrim(decided_by))<>lower(btrim($7))
           ORDER BY decided_at DESC,id DESC LIMIT 1
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(call_id)
    .bind(tool_name)
    .bind(input_digest)
    .bind(expected_effect)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let approval_request_id: Uuid = row.get("id");
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status='consumed', consumed_at=clock_timestamp(), updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2 AND status='approved'"#,
    )
    .bind(company_id)
    .bind(approval_request_id)
    .execute(&mut **tx)
    .await?;
    Ok(Some(ClaimedVerifier {
        approval_request_id,
        decided_by: row.get("decided_by"),
    }))
}

/// Record which admission consumed a claimed verifier approval.
async fn link_verifier_receipt_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    approval_request_id: Uuid,
    admission_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET consumed_receipt_id=$3, updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2 AND status='consumed'"#,
    )
    .bind(company_id)
    .bind(approval_request_id)
    .bind(admission_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

impl LiveTaskLease {
    /// `actor` holds this lease: the task is `in_progress`, not waiting on a
    /// human, checked out to `actor` (trimmed, case-insensitive), and the
    /// lease has not expired.
    fn is_live_for(&self, actor: &str) -> bool {
        self.state == "in_progress"
            && !self.requires_human
            && self
                .checked_out_by
                .as_deref()
                .is_some_and(|owner| owner.trim().eq_ignore_ascii_case(actor.trim()))
            && self
                .checked_out_until
                .is_some_and(|expires_at| expires_at > Utc::now())
    }
}

/// Lock the task row and load its lease.
async fn lock_task_lease_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<LiveTaskLease, ApiError> {
    let lease_row = sqlx::query(
        r#"SELECT state,requires_human,checked_out_by,checked_out_until
           FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| internal("load agent hook task lease", error))?;
    let Some(lease_row) = lease_row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "task not found"})),
        ));
    };
    Ok(LiveTaskLease {
        state: lease_row.get("state"),
        requires_human: lease_row.get("requires_human"),
        checked_out_by: lease_row.get("checked_out_by"),
        checked_out_until: lease_row.get("checked_out_until"),
    })
}

async fn refused(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    call_id: &str,
    tool_name: &str,
    effect: &ToolEffect,
    input_digest: &str,
    governance: &Value,
    reason: &str,
) -> Result<Json<Value>, ApiError> {
    let receipt_id = insert_agent_hook_event(
        &mut tx,
        company_id,
        actor,
        "agent_tool_admission_refused",
        task_id,
        json!({
            "schema": ADMISSION_SCHEMA,
            "call_id": call_id,
            "tool_name": tool_name,
            "effect": effect,
            "input_digest": input_digest,
            "reason": reason,
            "governance": governance,
        }),
        "denied",
        "warning",
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal("commit refused agent hook admission", error))?;
    let mut response = json!({
        "allowed": false,
        "reason": reason,
        "refusal_receipt_id": receipt_id,
        "execution_lane": if effect.vcs { "vcs_broker" } else { "company_os" },
    });
    if reason == STATE_READBACK_REQUIRED {
        response["state_readback_path"] = json!(state_readback_path(company_id));
    }
    Ok(Json(response))
}

/// Outcome of the cost-incurring budget gate.
#[derive(Debug)]
enum BudgetGate {
    Allowed(Value),
    Refused(&'static str),
}

/// Budget gate for a cost-incurring tool call. The cap is always finite: an
/// agent with no positive `budget_monthly_cents` inherits the company default
/// (see `spend_identity::effective_agent_monthly_cap_cents_tx`), so a NULL
/// budget is never an unbounded one.
async fn evaluate_cost_budget_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    agent: &super::spend_identity::ResolvedSpendAgent,
) -> Result<BudgetGate, ApiError> {
    let cap = super::spend_identity::effective_agent_monthly_cap_cents_tx(tx, company_id, agent)
        .await
        .map_err(|error| internal("resolve hook monthly budget cap", error))?;
    let spend = super::spend_identity::monthly_agent_spend_tx(tx, company_id, agent.id)
        .await
        .map_err(|error| internal("load hook budget usage", error))?;
    if spend.unresolved_events > 0 {
        return Ok(BudgetGate::Refused("agent_spend_identity_unresolved"));
    }
    if spend.spend_cents >= cap.cents {
        return Ok(BudgetGate::Refused("agent_monthly_budget_exhausted"));
    }
    Ok(BudgetGate::Allowed(json!({
        "allowed": true,
        "company_agent_id": agent.id,
        "spend_cents": spend.spend_cents,
        "budget_cents": cap.cents,
        "budget_source": cap.source.as_str(),
        "remaining_cents": cap.cents - spend.spend_cents,
    })))
}

async fn post_admission(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<AdmissionBody>,
) -> Result<Json<Value>, ApiError> {
    validate_common(
        &body.schema,
        ADMISSION_SCHEMA,
        body.company_id,
        company_id,
        body.task_lease_id.as_deref(),
        &body.call_id,
        &body.tool_name,
        &body.input_digest,
        body.session_id.as_deref(),
    )?;
    if body
        .input_summary
        .as_ref()
        .is_some_and(|value| value.len() > 2_048)
    {
        return Err(bad_request("input_summary exceeds 2048 bytes"));
    }
    if !body.effect.mutating && !body.effect.cost_incurring && !body.effect.high_stakes {
        return Err(bad_request("admission endpoint requires a governed effect"));
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| internal("begin agent hook admission", error))?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TOOLS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TOOLS).await?;

    let prior_receipt: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM governance_events
           WHERE company_id=$1 AND action='agent_tool_receipt'
             AND subject_type='task' AND subject_id=$2
             AND payload->>'call_id'=$3
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(body.task_id.to_string())
    .bind(&body.call_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| internal("check prior agent tool receipt", error))?;
    if prior_receipt.is_some() {
        return Err(conflict("tool call already has a terminal receipt"));
    }

    let lease = lock_task_lease_tx(&mut tx, company_id, body.task_id).await?;
    if !lease.is_live_for(&actor) {
        return refused(
            tx,
            company_id,
            body.task_id,
            &actor,
            &body.call_id,
            &body.tool_name,
            &body.effect,
            &body.input_digest,
            &governance,
            "active_task_lease_required",
        )
        .await;
    }

    // Operating rule "memory loss": after a context wipe, no governed effect
    // until the agent has read the task's current state back.
    if company_os_core::operating_rules::state_readback_pending_tx(
        &mut tx,
        company_id,
        body.task_id,
        &actor,
    )
    .await
    .map_err(|error| internal("check agent state readback", error))?
    {
        return refused(
            tx,
            company_id,
            body.task_id,
            &actor,
            &body.call_id,
            &body.tool_name,
            &body.effect,
            &body.input_digest,
            &governance,
            STATE_READBACK_REQUIRED,
        )
        .await;
    }

    if body.effect.vcs {
        return refused(
            tx,
            company_id,
            body.task_id,
            &actor,
            &body.call_id,
            &body.tool_name,
            &body.effect,
            &body.input_digest,
            &governance,
            "direct_vcs_forbidden_use_broker",
        )
        .await;
    }

    let mut budget = json!({"allowed": true, "reason": "not_cost_incurring"});
    if body.effect.cost_incurring {
        let agent =
            super::spend_identity::resolve_active_spend_agent_tx(&mut tx, company_id, &actor)
                .await
                .map_err(|error| internal("resolve hook budget identity", error))?;
        let Some(agent) = agent else {
            return refused(
                tx,
                company_id,
                body.task_id,
                &actor,
                &body.call_id,
                &body.tool_name,
                &body.effect,
                &body.input_digest,
                &governance,
                "cost_agent_identity_unresolved",
            )
            .await;
        };
        match evaluate_cost_budget_tx(&mut tx, company_id, &agent).await? {
            BudgetGate::Allowed(allowed) => budget = allowed,
            BudgetGate::Refused(reason) => {
                if reason == "agent_monthly_budget_exhausted" {
                    crate::observability::emit_alert(crate::observability::Alert {
                        severity: crate::observability::AlertSeverity::Warning,
                        title: format!(
                            "Agent monthly budget exhausted: agent {} (company {company_id})",
                            agent.id
                        ),
                        message: format!(
                            "Cost-incurring tool call {} refused for agent {} (company {company_id}, task {}): monthly cap reached",
                            body.tool_name, agent.id, body.task_id
                        ),
                    });
                }
                return refused(
                    tx,
                    company_id,
                    body.task_id,
                    &actor,
                    &body.call_id,
                    &body.tool_name,
                    &body.effect,
                    &body.input_digest,
                    &governance,
                    reason,
                )
                .await;
            }
        }
    }

    let mut claimed_verifier = None;
    let verifier = if body.effect.high_stakes {
        let expected_effect = serde_json::to_value(&body.effect)
            .map_err(|error| internal("serialize hook effect for verifier match", error))?;
        let claimed = claim_high_stakes_verifier_tx(
            &mut tx,
            company_id,
            body.task_id,
            &body.call_id,
            &body.tool_name,
            &body.input_digest,
            &expected_effect,
            &actor,
        )
        .await
        .map_err(|error| internal("claim separate hook verifier", error))?;
        let Some(claimed) = claimed else {
            return refused(
                tx,
                company_id,
                body.task_id,
                &actor,
                &body.call_id,
                &body.tool_name,
                &body.effect,
                &body.input_digest,
                &governance,
                "separate_verifier_receipt_required",
            )
            .await;
        };
        let verifier = json!({
            "separate": true,
            "receipt_id": claimed.approval_request_id,
            "verifier": claimed.decided_by,
            "one_shot": true,
        });
        claimed_verifier = Some(claimed.approval_request_id);
        verifier
    } else {
        json!({"separate": false, "reason": "not_high_stakes"})
    };

    let expires_at = Utc::now() + Duration::seconds(ADMISSION_TTL_SECONDS);
    let admission_id = insert_agent_hook_event(
        &mut tx,
        company_id,
        &actor,
        "agent_tool_admitted",
        body.task_id,
        json!({
            "schema": ADMISSION_SCHEMA,
            "call_id": body.call_id,
            "tool_name": body.tool_name,
            "effect": body.effect,
            "input_digest": body.input_digest,
            "input_summary": body.input_summary,
            "session_id": body.session_id,
            "expires_at": expires_at,
            "lease": {
                "source": "tasks.checked_out_by+checked_out_until",
                "checked_out_until": lease.checked_out_until,
                "opaque_claim_present": body.task_lease_id.is_some(),
            },
            "budget": budget.clone(),
            "verifier": verifier.clone(),
            "governance": governance,
        }),
        "allowed",
        "info",
    )
    .await?;
    if let Some(approval_request_id) = claimed_verifier {
        link_verifier_receipt_tx(&mut tx, company_id, approval_request_id, admission_id)
            .await
            .map_err(|error| internal("link hook verifier to admission", error))?;
    }
    tx.commit()
        .await
        .map_err(|error| internal("commit agent hook admission", error))?;

    Ok(Json(json!({
        "allowed": true,
        // Admission is the ladder's `will_execute` rung: the call parsed,
        // passed governance, and the harness is now committed to running it.
        "ack": AckLevel::WillExecute.slug(),
        "admission_id": admission_id,
        "expires_at": expires_at,
        "budget": budget,
        "verifier": verifier,
        "execution_lane": "company_os",
        "lease": {"source": "tasks.checked_out_by+checked_out_until"},
    })))
}

/// The tool-receipt streak escalation, as one named seam so the production
/// path and its test raise the identical envelope (bead
/// hsm-doctrine-escalation-envelope-66ki).
///
/// Below the threshold there is no escalation at all — a single failure is
/// noise, and an envelope that fires on noise trains operators to ignore it.
pub(crate) const TOOL_FAILURE_ESCALATION_THRESHOLD: usize = 2;

pub(crate) fn tool_failure_escalation(
    company_id: Uuid,
    receipt_id: Uuid,
    consecutive_failures: usize,
) -> Option<EscalationEnvelope> {
    if consecutive_failures < TOOL_FAILURE_ESCALATION_THRESHOLD {
        return None;
    }
    EscalationEnvelope::new(
        EscalationSource::AgentToolReceipts,
        EscalationScope::Company,
        &company_id.to_string(),
        EscalationReason::ConsecutiveFailureStreak,
        Some(consecutive_failures as u64),
        Some(TOOL_FAILURE_ESCALATION_THRESHOLD as u64),
        &format!("governance_event:{receipt_id}"),
        RequestedAuthority::Advise,
    )
    .ok()
}

async fn post_receipt(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ReceiptBody>,
) -> Result<Json<Value>, ApiError> {
    validate_common(
        &body.schema,
        RECEIPT_SCHEMA,
        body.company_id,
        company_id,
        body.task_lease_id.as_deref(),
        &body.call_id,
        &body.tool_name,
        &body.input_digest,
        body.session_id.as_deref(),
    )?;
    if !matches!(body.outcome.as_str(), "success" | "failure") {
        return Err(bad_request("outcome must be success or failure"));
    }
    if !valid_digest(&body.result_digest) {
        return Err(bad_request("result_digest must be sha256:<64 hex>"));
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| internal("begin agent hook receipt", error))?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TOOLS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TOOLS).await?;

    // Scope by actor as well as call_id: call_id is client-chosen, so without
    // pinning the actor, any SCOPE_TOOLS principal in the company could match
    // (and therefore write a terminal receipt for, or be locked out by) a
    // call_id another agent's admission happened to use.
    let existing = sqlx::query(
        r#"SELECT id,payload FROM governance_events
           WHERE company_id=$1 AND action='agent_tool_receipt'
             AND subject_type='task' AND subject_id=$2
             AND payload->>'call_id'=$3 AND actor=$4
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(body.task_id.to_string())
    .bind(&body.call_id)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| internal("load existing agent hook receipt", error))?;
    if let Some(existing) = existing {
        let payload: Value = existing.get("payload");
        let exact = payload.get("tool_name").and_then(Value::as_str)
            == Some(body.tool_name.as_str())
            && payload.get("input_digest").and_then(Value::as_str)
                == Some(body.input_digest.as_str())
            && payload.get("result_digest").and_then(Value::as_str)
                == Some(body.result_digest.as_str())
            && payload.get("outcome").and_then(Value::as_str) == Some(body.outcome.as_str());
        if !exact {
            return Err(conflict(
                "call_id already has a different immutable receipt",
            ));
        }
        tx.commit()
            .await
            .map_err(|error| internal("commit idempotent hook receipt", error))?;
        return Ok(Json(json!({
            "recorded": true,
            "ack": AckLevel::from_hook_outcome(&body.outcome).map(AckLevel::slug),
            "receipt_id": existing.get::<Uuid, _>("id"),
            "idempotent_replay": true,
            "repair": body.outcome == "failure",
            "context_recovery_path": if body.outcome == "failure" {
                Some(format!("/api/company/companies/{company_id}/ops/overview"))
            } else {
                None
            },
        })));
    }

    let admitted = sqlx::query(
        r#"SELECT id,payload FROM governance_events
           WHERE company_id=$1 AND action='agent_tool_admitted'
             AND subject_type='task' AND subject_id=$2
             AND payload->>'call_id'=$3 AND actor=$4
             AND created_at>clock_timestamp()-($5::bigint*interval '1 second')
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(body.task_id.to_string())
    .bind(&body.call_id)
    .bind(&actor)
    .bind(ADMISSION_TTL_SECONDS + RECEIPT_LOOKBACK_GRACE_SECONDS)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| internal("load agent tool admission", error))?;
    let Some(admitted) = admitted else {
        let evidence_id = insert_agent_hook_event(
            &mut tx,
            company_id,
            &actor,
            "agent_tool_unadmitted_result_refused",
            body.task_id,
            json!({
                "schema": RECEIPT_SCHEMA,
                "call_id": body.call_id,
                "tool_name": body.tool_name,
                "input_digest": body.input_digest,
                "result_digest": body.result_digest,
                "outcome": body.outcome,
                "governance": governance,
            }),
            "denied",
            "error",
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| internal("commit unadmitted tool evidence", error))?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "matching live tool admission required",
                "refusal_receipt_id": evidence_id,
            })),
        ));
    };
    let admitted_payload: Value = admitted.get("payload");
    let expected_effect = serde_json::to_value(&body.effect)
        .map_err(|error| internal("serialize hook effect", error))?;
    let exact_admission = admitted_payload.get("tool_name").and_then(Value::as_str)
        == Some(body.tool_name.as_str())
        && admitted_payload.get("input_digest").and_then(Value::as_str)
            == Some(body.input_digest.as_str())
        && admitted_payload.get("effect") == Some(&expected_effect);
    if !exact_admission {
        return Err(conflict(
            "tool result does not match its immutable admission",
        ));
    }

    let receipt_id = insert_agent_hook_event(
        &mut tx,
        company_id,
        &actor,
        "agent_tool_receipt",
        body.task_id,
        json!({
            "schema": RECEIPT_SCHEMA,
            "call_id": body.call_id,
            "admission_id": admitted.get::<Uuid, _>("id"),
            "tool_name": body.tool_name,
            "effect": body.effect,
            "input_digest": body.input_digest,
            "result_digest": body.result_digest,
            "outcome": body.outcome,
            "session_id": body.session_id,
            "repair": body.outcome == "failure",
            "governance": governance,
        }),
        if body.outcome == "success" {
            "succeeded"
        } else {
            "failed"
        },
        if body.outcome == "success" {
            "info"
        } else {
            "error"
        },
    )
    .await?;

    let recent_outcomes: Vec<String> = sqlx::query_scalar(
        r#"SELECT payload->>'outcome' FROM governance_events
           WHERE company_id=$1 AND action='agent_tool_receipt'
             AND subject_type='task' AND subject_id=$2 AND actor=$3
           ORDER BY created_at DESC,id DESC LIMIT 20"#,
    )
    .bind(company_id)
    .bind(body.task_id.to_string())
    .bind(&actor)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| internal("count consecutive hook failures", error))?;
    let consecutive_failures = recent_outcomes
        .iter()
        .take_while(|outcome| outcome.as_str() == "failure")
        .count();
    let escalation = tool_failure_escalation(company_id, receipt_id, consecutive_failures);
    if let Some(envelope) = &escalation {
        insert_agent_hook_event(
            &mut tx,
            company_id,
            &actor,
            "agent_tool_escalation",
            body.task_id,
            envelope.to_json(),
            "escalated",
            "warning",
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|error| internal("commit agent tool receipt", error))?;

    // The envelope was recorded in the same transaction as the triggering
    // receipt. CCIR evaluation follows the commit so a trip cannot erase the
    // immutable observation it acts on.
    // An armed CCIR condition may act on this envelope (raise posture,
    // receipted). Evidence, not control flow: a trip failure is logged and
    // must not fail the receipt that already committed.
    let ccir_trips = match &escalation {
        Some(envelope) => super::ccir_registry::trip_if_armed(pool, company_id, envelope)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(
                    target: "hsm.company_os.ccir",
                    company_id = %company_id,
                    %error,
                    "CCIR trip evaluation failed after tool-receipt escalation"
                );
                Vec::new()
            }),
        None => Vec::new(),
    };
    Ok(Json(json!({
        "recorded": true,
        "ack": AckLevel::from_hook_outcome(&body.outcome).map(AckLevel::slug),
        "receipt_id": receipt_id,
        "repair": body.outcome == "failure",
        "consecutive_failures": consecutive_failures,
        "escalation": escalation.map(|envelope| envelope.to_json()),
        "ccir_trips": ccir_trips
            .iter()
            .map(super::ccir_registry::CcirTrip::to_json)
            .collect::<Vec<_>>(),
        "context_recovery_path": if body.outcome == "failure" {
            Some(format!("/api/company/companies/{company_id}/ops/overview"))
        } else {
            None
        },
    })))
}

fn validate_continuity_body(
    schema: &str,
    expected_schema: &str,
    company_id: Uuid,
    path_company_id: Uuid,
    session_id: Option<&str>,
) -> Result<(), ApiError> {
    if schema != expected_schema {
        return Err(bad_request("unsupported agent-hook schema"));
    }
    if company_id != path_company_id {
        return Err(bad_request("body company_id must match path"));
    }
    if session_id.is_some_and(|item| !bounded(item, MAX_OPAQUE_ID)) {
        return Err(bad_request(
            "session_id must contain at most 256 safe characters",
        ));
    }
    Ok(())
}

/// A harness reports that the agent holding `task_id` lost its context
/// (compaction, resume, clear). Governed tool admission then refuses that
/// agent on that task until `post_state_readback` hands it the current state.
async fn post_context_reset(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ContextResetBody>,
) -> Result<Json<Value>, ApiError> {
    validate_continuity_body(
        &body.schema,
        CONTEXT_RESET_SCHEMA,
        body.company_id,
        company_id,
        body.session_id.as_deref(),
    )?;
    if !CONTEXT_RESET_SOURCES.contains(&body.source.as_str()) {
        return Err(bad_request("source must be compact, resume, or clear"));
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| internal("begin agent context reset", error))?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TOOLS).await?;
    let (actor, _governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TOOLS).await?;
    if !lock_task_lease_tx(&mut tx, company_id, body.task_id)
        .await?
        .is_live_for(&actor)
    {
        return Err(conflict(
            "context reset requires the caller's live task lease",
        ));
    }
    let seq = company_os_core::operating_rules::record_context_reset_tx(
        &mut tx,
        company_id,
        body.task_id,
        &actor,
        &body.source,
    )
    .await
    .map_err(|error| internal("record agent context reset", error))?;
    let receipt_id = insert_agent_hook_event(
        &mut tx,
        company_id,
        &actor,
        "agent_context_reset",
        body.task_id,
        json!({
            "schema": CONTEXT_RESET_SCHEMA,
            "source": body.source,
            "session_id": body.session_id,
            "continuity_seq": seq,
        }),
        "recorded",
        "info",
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal("commit agent context reset", error))?;
    Ok(Json(json!({
        "recorded": true,
        "receipt_id": receipt_id,
        "state_readback_required": true,
        "state_readback_path": state_readback_path(company_id),
    })))
}

/// Hand the lease holder the task's current ledger-derived state (the handoff
/// brief) and record that it was delivered. This is the only writer of a
/// readback row, so a readback always names state the agent was given.
async fn post_state_readback(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<StateReadbackBody>,
) -> Result<Json<Value>, ApiError> {
    validate_continuity_body(
        &body.schema,
        STATE_READBACK_SCHEMA,
        body.company_id,
        company_id,
        body.session_id.as_deref(),
    )?;
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| internal("begin agent state readback", error))?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TOOLS).await?;
    let (actor, _governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_TOOLS).await?;
    if !lock_task_lease_tx(&mut tx, company_id, body.task_id)
        .await?
        .is_live_for(&actor)
    {
        return Err(conflict(
            "state readback requires the caller's live task lease",
        ));
    }
    let brief = super::handoff_brief::build_handoff_brief(&mut *tx, body.task_id)
        .await
        .map_err(|error| internal("build agent state readback brief", error))?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "task not found"})),
            )
        })?;
    let brief_bytes = serde_json::to_vec(&brief)
        .map_err(|error| internal("serialize agent state readback brief", error))?;
    let state_digest = format!("{:x}", sha2::Sha256::digest(&brief_bytes));
    let seq = company_os_core::operating_rules::record_state_readback_tx(
        &mut tx,
        company_id,
        body.task_id,
        &actor,
        &state_digest,
    )
    .await
    .map_err(|error| internal("record agent state readback", error))?;
    let receipt_id = insert_agent_hook_event(
        &mut tx,
        company_id,
        &actor,
        "agent_state_readback",
        body.task_id,
        json!({
            "schema": STATE_READBACK_SCHEMA,
            "session_id": body.session_id,
            "state_digest": format!("sha256:{state_digest}"),
            "continuity_seq": seq,
        }),
        "recorded",
        "info",
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal("commit agent state readback", error))?;
    Ok(Json(json!({
        "recorded": true,
        "receipt_id": receipt_id,
        "state_digest": format!("sha256:{state_digest}"),
        "state": brief,
        "context_recovery_path": format!("/api/company/companies/{company_id}/ops/overview"),
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-hooks/admission",
            post(post_admission),
        )
        .route(
            "/api/company/companies/:company_id/agent-hooks/receipts",
            post(post_receipt),
        )
        .route(
            "/api/company/companies/:company_id/agent-hooks/context-reset",
            post(post_context_reset),
        )
        .route(
            "/api/company/companies/:company_id/agent-hooks/state-readback",
            post(post_state_readback),
        )
}

#[cfg(test)]
mod continuity_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_and_bounded_identifiers_fail_closed() {
        assert!(valid_digest(&format!("sha256:{}", "a".repeat(64))));
        assert!(!valid_digest("sha256:abc"));
        assert!(bounded("call-1", MAX_CALL_ID));
        assert!(!bounded("bad\ncall", MAX_CALL_ID));
        assert!(!bounded(&"x".repeat(MAX_CALL_ID + 1), MAX_CALL_ID));
    }

    /// Seed a company with one active agent, an optional company default cap,
    /// and current-month spend bound to that agent.
    async fn seed_budget_scenario(
        pool: &sqlx::PgPool,
        slug: &str,
        agent_budget_cents: Option<i32>,
        company_default_cents: Option<i32>,
        spend_cents: i64,
    ) -> Uuid {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let agent_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_agents(company_id,name,status,budget_monthly_cents)
               VALUES($1,'budget-hook-agent','active',$2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(agent_budget_cents)
        .fetch_one(pool)
        .await
        .expect("seed agent");
        if let Some(default_cents) = company_default_cents {
            sqlx::query(
                r#"INSERT INTO company_llm_gateway_policy
                       (company_id,agent_default_monthly_budget_cents)
                   VALUES($1,$2)"#,
            )
            .bind(company_id)
            .bind(default_cents)
            .execute(pool)
            .await
            .expect("seed company default budget");
        }
        sqlx::query(
            r#"INSERT INTO spend_events(company_id,company_agent_id,kind,amount)
               VALUES($1,$2,'llm',$3::bigint::numeric/100)"#,
        )
        .bind(company_id)
        .bind(agent_id)
        .bind(spend_cents)
        .execute(pool)
        .await
        .expect("seed spend");
        company_id
    }

    async fn budget_gate(pool: &sqlx::PgPool, company_id: Uuid) -> BudgetGate {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .expect("begin tenant transaction");
        let agent = super::super::spend_identity::resolve_active_spend_agent_tx(
            &mut tx,
            company_id,
            "budget-hook-agent",
        )
        .await
        .expect("resolve agent")
        .expect("agent resolves");
        let gate = evaluate_cost_budget_tx(&mut tx, company_id, &agent)
            .await
            .expect("budget gate evaluates");
        tx.rollback().await.expect("rollback");
        gate
    }

    // Not run in the session that wrote it (no build/test allowed there).
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn null_budget_agent_over_company_default_is_refused(pool: sqlx::PgPool) {
        // The company default (not the environment) is set so the result does
        // not depend on HSM_AGENT_DEFAULT_MONTHLY_BUDGET_CENTS.
        let company_id =
            seed_budget_scenario(&pool, "hook-null-budget-over", None, Some(10_000), 12_000).await;
        match budget_gate(&pool, company_id).await {
            BudgetGate::Refused(reason) => assert_eq!(reason, "agent_monthly_budget_exhausted"),
            other => {
                panic!("a NULL-budget agent over the company default must be refused: {other:?}")
            }
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn zero_budget_agent_inherits_company_default_instead_of_being_unbounded(
        pool: sqlx::PgPool,
    ) {
        let company_id = seed_budget_scenario(
            &pool,
            "hook-zero-budget-over",
            Some(0),
            Some(10_000),
            12_000,
        )
        .await;
        match budget_gate(&pool, company_id).await {
            BudgetGate::Refused(reason) => assert_eq!(reason, "agent_monthly_budget_exhausted"),
            other => panic!("an explicit zero must not disable the cap: {other:?}"),
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn explicit_agent_budget_wins_over_company_default(pool: sqlx::PgPool) {
        let company_id = seed_budget_scenario(
            &pool,
            "hook-explicit-budget-wins",
            Some(50_000),
            Some(10_000),
            12_000,
        )
        .await;
        match budget_gate(&pool, company_id).await {
            BudgetGate::Allowed(budget) => {
                assert_eq!(budget["budget_cents"], 50_000);
                assert_eq!(budget["budget_source"], "agent");
            }
            other => panic!("the agent's own larger budget must govern: {other:?}"),
        }
    }

    #[test]
    fn effect_round_trip_is_exact() {
        let effect = ToolEffect {
            mutating: true,
            cost_incurring: false,
            vcs: true,
            high_stakes: true,
        };
        let value = serde_json::to_value(&effect).unwrap();
        let decoded: ToolEffect = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(decoded, effect);

        // deny_unknown_fields must actually reject an extra field: the
        // admission-vs-receipt comparison in post_receipt trusts ToolEffect's
        // shape to be exactly these four flags, nothing more.
        let mut with_extra = value.clone();
        with_extra["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<ToolEffect>(with_extra).is_err());

        // A differently-shaped effect must not compare equal: post_receipt's
        // exact_admission check relies on this to catch a receipt whose
        // effect diverges from what was admitted.
        let mismatched = ToolEffect {
            cost_incurring: true,
            ..effect
        };
        assert_ne!(serde_json::to_value(&mismatched).unwrap(), value);
    }

    const HOOK_DIGEST: &str =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111";

    fn high_stakes_effect() -> Value {
        serde_json::to_value(ToolEffect {
            mutating: true,
            cost_incurring: false,
            vcs: false,
            high_stakes: true,
        })
        .expect("serialize effect")
    }

    /// Record a separate person's decision on one exact high-stakes call.
    async fn seed_hook_verifier(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        decided_by: &str,
        expires_in_seconds: i64,
    ) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_approval_requests
                 (company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
                  request_payload,policy_reason,status,requested_by,decided_by,decided_at,
                  expires_at)
               VALUES($1,'agent_tool_calls','high','agent_tool_call','task',$2,$3,
                      'high-stakes hook call','approved','agent:deployer',$4,
                      clock_timestamp(),
                      clock_timestamp() + ($5::bigint * interval '1 second'))
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .bind(json!({
            "call_id": "call-1",
            "tool_name": "deploy",
            "input_digest": HOOK_DIGEST,
            "effect": high_stakes_effect(),
        }))
        .bind(decided_by)
        .bind(expires_in_seconds)
        .fetch_one(pool)
        .await
        .expect("seed hook verifier approval")
    }

    async fn claim(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        actor: &str,
    ) -> Option<Uuid> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .expect("begin");
        let claimed = claim_high_stakes_verifier_tx(
            &mut tx,
            company_id,
            task_id,
            "call-1",
            "deploy",
            HOOK_DIGEST,
            &high_stakes_effect(),
            actor,
        )
        .await
        .expect("claim verifier");
        tx.commit().await.expect("commit");
        claimed.map(|claimed| claimed.approval_request_id)
    }

    async fn seed_hook_company(pool: &sqlx::PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_high_stakes_verifier_admits_its_call_only_once(pool: sqlx::PgPool) {
        let company_id = seed_hook_company(&pool, "hook-verifier-once").await;
        let task_id = Uuid::new_v4();
        let approval = seed_hook_verifier(&pool, company_id, task_id, "operator:alice", 600).await;

        let first = claim(&pool, company_id, task_id, "agent:deployer").await;
        assert_eq!(first, Some(approval), "the approved call is admitted");
        let status: String =
            sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
                .bind(approval)
                .fetch_one(&pool)
                .await
                .expect("load approval");
        assert_eq!(status, "consumed", "admission consumes the approval");

        let replay = claim(&pool, company_id, task_id, "agent:deployer").await;
        assert_eq!(
            replay, None,
            "a consumed approval cannot admit the call again"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_lapsed_or_self_decided_verifier_admits_nothing(pool: sqlx::PgPool) {
        let company_id = seed_hook_company(&pool, "hook-verifier-refused").await;
        let lapsed_task = Uuid::new_v4();
        seed_hook_verifier(&pool, company_id, lapsed_task, "operator:alice", -1).await;
        assert_eq!(
            claim(&pool, company_id, lapsed_task, "agent:deployer").await,
            None,
            "an expired approval admits nothing"
        );

        let own_task = Uuid::new_v4();
        seed_hook_verifier(&pool, company_id, own_task, "agent:deployer", 600).await;
        assert_eq!(
            claim(&pool, company_id, own_task, " Agent:Deployer ").await,
            None,
            "the acting agent cannot verify its own call"
        );
    }
}
