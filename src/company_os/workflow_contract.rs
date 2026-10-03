//! Workflow Contract enforcement — Goal/Risk/Abort pre-execution declarations.
//!
//! Every workflow declares its contract before executing:
//!
//! ```json
//! {
//!   "goal": "Migrate user table to new schema",
//!   "risks": [
//!     { "id": "r1", "description": "Data loss if rollback fails", "severity": "high", "mitigation": "Take snapshot first" }
//!   ],
//!   "abort_conditions": [
//!     { "id": "a1", "condition": "Orphaned rows > 0 after step 2", "check": "orphan_count", "threshold": 0 }
//!   ],
//!   "constraints": {
//!     "max_duration_minutes": 30,
//!     "max_tool_calls": 50,
//!     "allowed_action_kinds": ["tool_execution", "memory_write"],
//!     "forbidden_tools": ["data_delete_all"]
//!   }
//! }
//! ```
//!
//! The OS enforces this contract continuously:
//! - Before every action: check constraints + abort conditions
//! - On every transition: verify goal alignment
//! - On violation: pause/abort + immutable violation record

use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowContract {
    pub goal: String,
    #[serde(default)]
    pub risks: Vec<Risk>,
    #[serde(default)]
    pub abort_conditions: Vec<AbortCondition>,
    #[serde(default)]
    pub constraints: Constraints,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Risk {
    pub id: String,
    pub description: String,
    #[serde(default = "default_severity")]
    pub severity: String,
    #[serde(default)]
    pub mitigation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AbortCondition {
    pub id: String,
    pub condition: String,
    #[serde(default)]
    pub check: Option<String>,
    #[serde(default)]
    pub threshold: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Constraints {
    pub max_duration_minutes: Option<i64>,
    pub max_tool_calls: Option<i64>,
    #[serde(default)]
    pub allowed_action_kinds: Vec<String>,
    #[serde(default)]
    pub forbidden_tools: Vec<String>,
}

fn default_severity() -> String {
    "medium".into()
}

/// Result of evaluating a contract against current state.
#[derive(Debug, Clone, Serialize)]
pub struct ContractEvaluation {
    pub workflow_id: Uuid,
    pub contract_valid: bool,
    pub should_abort: bool,
    pub should_pause: bool,
    pub violations: Vec<Violation>,
    pub active_risks: Vec<ActiveRisk>,
    pub constraints_ok: bool,
    pub constraint_details: ConstraintStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct Violation {
    pub kind: String,
    pub reference: String,
    pub description: String,
    pub severity: String,
    pub recommended_action: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveRisk {
    pub risk_id: String,
    pub description: String,
    pub severity: String,
    pub mitigation: Option<String>,
    pub relevant_to_phase: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConstraintStatus {
    pub duration_ok: bool,
    pub duration_elapsed_minutes: Option<f64>,
    pub tool_calls_ok: bool,
    pub tool_calls_used: Option<i64>,
    pub action_kind_allowed: bool,
    pub tool_allowed: bool,
}

#[derive(Debug, sqlx::FromRow, Serialize)]
struct ViolationRow {
    id: Uuid,
    workflow_id: Uuid,
    company_id: Uuid,
    violation_kind: String,
    violation_ref: Option<String>,
    description: String,
    severity: String,
    action_taken: String,
    context: sqlx::types::Json<Value>,
    resolved: bool,
    resolved_by: Option<String>,
    resolved_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/contract/evaluate",
            post(evaluate_contract),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/contract/violations",
            get(list_violations).post(record_violation),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/contract/violations/:id/resolve",
            post(resolve_violation),
        )
        .route(
            "/api/company/companies/:company_id/workflows/:workflow_id/contract",
            get(get_contract),
        )
}

// ---------------------------------------------------------------------------
// Request/response bodies
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct EvaluateContractBody {
    /// Current action the agent wants to take
    #[serde(default)]
    pub proposed_action_kind: Option<String>,
    /// Tool the agent wants to call
    #[serde(default)]
    pub proposed_tool: Option<String>,
    /// Runtime metrics the agent reports (keyed by abort_condition.check)
    #[serde(default)]
    pub metrics: Value,
}

#[derive(Debug, Deserialize)]
pub struct RecordViolationBody {
    pub violation_kind: String,
    #[serde(default)]
    pub violation_ref: Option<String>,
    pub description: String,
    #[serde(default = "default_severity")]
    pub severity: String,
    #[serde(default = "default_action_taken")]
    pub action_taken: String,
    #[serde(default)]
    pub context: Value,
}

fn default_action_taken() -> String {
    "paused".into()
}

#[derive(Debug, Deserialize)]
pub struct ResolveBody {
    pub resolved_by: String,
    #[serde(default)]
    pub notes: Option<String>,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Core enforcement endpoint — agents call this before every consequential action.
/// Returns whether the contract permits proceeding and what violations exist.
async fn evaluate_contract(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<EvaluateContractBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    // Load workflow + contract
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let wf = sqlx::query_as::<_, WorkflowRow>(
        r#"SELECT company_id, phase, contract, created_at,
                  (SELECT COUNT(*) FROM company_tool_executions WHERE company_id = w.company_id
                   AND flow->>'workflow_id' = w.id::text) as tool_call_count
           FROM company_workflow_states w WHERE id = $1 AND company_id = $2"#,
    )
    .bind(workflow_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("workflow not found"))?;

    let contract: WorkflowContract =
        serde_json::from_value(wf.contract.clone()).unwrap_or_else(|_| WorkflowContract {
            goal: "No contract declared".into(),
            risks: vec![],
            abort_conditions: vec![],
            constraints: Constraints::default(),
        });

    let mut violations = Vec::new();
    let mut should_abort = false;
    let mut should_pause = false;

    // 1. Check abort conditions against provided metrics
    if let Some(metrics_obj) = body.metrics.as_object() {
        for ac in &contract.abort_conditions {
            if let Some(ref check_key) = ac.check {
                if let Some(metric_val) = metrics_obj.get(check_key) {
                    if check_threshold_violated(metric_val, ac.threshold.as_ref()) {
                        violations.push(Violation {
                            kind: "abort_triggered".into(),
                            reference: ac.id.clone(),
                            description: format!("Abort condition met: {}", ac.condition),
                            severity: "high".into(),
                            recommended_action: "abort".into(),
                        });
                        should_abort = true;
                    }
                }
            }
        }
    }

    // 2. Check constraints
    let now = Utc::now();
    let elapsed_minutes = (now - wf.created_at).num_seconds() as f64 / 60.0;

    let duration_ok = contract
        .constraints
        .max_duration_minutes
        .map(|max| elapsed_minutes <= max as f64)
        .unwrap_or(true);

    if !duration_ok {
        violations.push(Violation {
            kind: "constraint_exceeded".into(),
            reference: "max_duration_minutes".into(),
            description: format!(
                "Workflow exceeded max duration: {:.1} min > {} min",
                elapsed_minutes,
                contract.constraints.max_duration_minutes.unwrap_or(0)
            ),
            severity: "high".into(),
            recommended_action: "abort".into(),
        });
        should_abort = true;
    }

    let tool_calls_ok = contract
        .constraints
        .max_tool_calls
        .map(|max| wf.tool_call_count <= max)
        .unwrap_or(true);

    if !tool_calls_ok {
        violations.push(Violation {
            kind: "constraint_exceeded".into(),
            reference: "max_tool_calls".into(),
            description: format!(
                "Tool call limit exceeded: {} > {}",
                wf.tool_call_count,
                contract.constraints.max_tool_calls.unwrap_or(0)
            ),
            severity: "medium".into(),
            recommended_action: "pause".into(),
        });
        should_pause = true;
    }

    // 3. Check action kind constraint
    let action_kind_allowed = if let Some(ref proposed) = body.proposed_action_kind {
        if contract.constraints.allowed_action_kinds.is_empty() {
            true
        } else {
            contract.constraints.allowed_action_kinds.contains(proposed)
        }
    } else {
        true
    };

    if !action_kind_allowed {
        violations.push(Violation {
            kind: "constraint_exceeded".into(),
            reference: "allowed_action_kinds".into(),
            description: format!(
                "Action kind '{}' not in allowed list",
                body.proposed_action_kind.as_deref().unwrap_or("unknown")
            ),
            severity: "high".into(),
            recommended_action: "block".into(),
        });
        should_pause = true;
    }

    // 4. Check forbidden tools
    let tool_allowed = if let Some(ref proposed_tool) = body.proposed_tool {
        !contract.constraints.forbidden_tools.contains(proposed_tool)
    } else {
        true
    };

    if !tool_allowed {
        violations.push(Violation {
            kind: "constraint_exceeded".into(),
            reference: "forbidden_tools".into(),
            description: format!(
                "Tool '{}' is forbidden by contract",
                body.proposed_tool.as_deref().unwrap_or("unknown")
            ),
            severity: "high".into(),
            recommended_action: "block".into(),
        });
        should_pause = true;
    }

    // 5. Surface active risks relevant to current phase
    let active_risks: Vec<ActiveRisk> = contract
        .risks
        .iter()
        .map(|r| ActiveRisk {
            risk_id: r.id.clone(),
            description: r.description.clone(),
            severity: r.severity.clone(),
            mitigation: r.mitigation.clone(),
            relevant_to_phase: is_risk_relevant_to_phase(&r.severity, &wf.phase),
        })
        .collect();

    // Record violations if any
    if !violations.is_empty() {
        for v in &violations {
            sqlx::query(
                r#"INSERT INTO company_workflow_contract_violations
                   (workflow_id, company_id, violation_kind, violation_ref, description, severity, action_taken, context)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
            )
            .bind(workflow_id)
            .bind(wf.company_id)
            .bind(&v.kind)
            .bind(&v.reference)
            .bind(&v.description)
            .bind(&v.severity)
            .bind(&v.recommended_action)
            .bind(json!({
                "proposed_action_kind": body.proposed_action_kind,
                "proposed_tool": body.proposed_tool,
                "elapsed_minutes": elapsed_minutes,
                "tool_call_count": wf.tool_call_count,
            }))
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
    }

    let contract_valid = violations.is_empty();

    let eval = ContractEvaluation {
        workflow_id,
        contract_valid,
        should_abort,
        should_pause: should_pause && !should_abort,
        violations,
        active_risks,
        constraints_ok: duration_ok && tool_calls_ok && action_kind_allowed && tool_allowed,
        constraint_details: ConstraintStatus {
            duration_ok,
            duration_elapsed_minutes: Some(elapsed_minutes),
            tool_calls_ok,
            tool_calls_used: Some(wf.tool_call_count),
            action_kind_allowed,
            tool_allowed,
        },
    };

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_contract_evaluated",
        "workflow_state",
        &workflow_id.to_string(),
        json!({
            "contract_valid": eval.contract_valid,
            "should_abort": eval.should_abort,
            "should_pause": eval.should_pause,
            "violation_count": eval.violations.len(),
            "constraints_ok": eval.constraints_ok,
            "proposed_action_kind": body.proposed_action_kind.as_deref(),
            "proposed_tool": body.proposed_tool.as_deref(),
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!(eval)))
}

async fn get_contract(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let contract: Value = sqlx::query_scalar(
        "SELECT contract FROM company_workflow_states WHERE id = $1 AND company_id = $2",
    )
    .bind(workflow_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("workflow not found"))?;

    Ok(Json(
        json!({ "company_id": company_id, "workflow_id": workflow_id, "contract": contract }),
    ))
}

async fn list_violations(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    ensure_workflow_company(pool, workflow_id, company_id).await?;

    let rows = sqlx::query_as::<_, ViolationRow>(
        r#"SELECT id, workflow_id, company_id, violation_kind, violation_ref,
                  description, severity, action_taken,
                  context, resolved, resolved_by, resolved_at, created_at
           FROM company_workflow_contract_violations
           WHERE workflow_id = $1 AND company_id = $2
           ORDER BY created_at DESC"#,
    )
    .bind(workflow_id)
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    let unresolved = rows.iter().filter(|r| !r.resolved).count();

    Ok(Json(json!({
        "violations": rows,
        "total": rows.len(),
        "unresolved": unresolved,
    })))
}

async fn record_violation(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RecordViolationBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    ensure_workflow_company(pool, workflow_id, company_id).await?;

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let violation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_contract_violations
           (workflow_id, company_id, violation_kind, violation_ref, description, severity, action_taken, context)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           RETURNING id"#,
    )
    .bind(workflow_id)
    .bind(company_id)
    .bind(&body.violation_kind)
    .bind(&body.violation_ref)
    .bind(&body.description)
    .bind(&body.severity)
    .bind(&body.action_taken)
    .bind(sqlx::types::Json(&body.context))
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    // If action is abort, transition workflow to failed
    if body.action_taken == "aborted" {
        let _ = sqlx::query(
            r#"UPDATE company_workflow_states SET
                phase = 'failed',
                failed_reason = $2,
                updated_at = NOW()
               WHERE id = $1 AND company_id = $3 AND phase != 'failed'"#,
        )
        .bind(workflow_id)
        .bind(format!("Contract violation: {}", body.description))
        .bind(company_id)
        .execute(&mut *tx)
        .await;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_contract_violation_recorded",
        "workflow_contract_violation",
        &violation_id.to_string(),
        json!({
            "workflow_id": workflow_id,
            "violation_kind": &body.violation_kind,
            "violation_ref": &body.violation_ref,
            "severity": &body.severity,
            "action_taken": &body.action_taken,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "recorded": true, "workflow_id": workflow_id })),
    ))
}

async fn resolve_violation(
    State(st): State<ConsoleState>,
    Path((company_id, workflow_id, violation_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ResolveBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    ensure_workflow_company(pool, workflow_id, company_id).await?;

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKFLOW,
    )
    .await?;
    let affected = sqlx::query(
        r#"UPDATE company_workflow_contract_violations SET
            resolved = TRUE,
            resolved_by = $2,
            resolved_at = NOW()
           WHERE id = $1 AND workflow_id = $3 AND company_id = $4 AND resolved = FALSE"#,
    )
    .bind(violation_id)
    .bind(&body.resolved_by)
    .bind(workflow_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(db_err)?
    .rows_affected();

    if affected == 0 {
        return Err(not_found("violation not found or already resolved"));
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_contract_violation_resolved",
        "workflow_contract_violation",
        &violation_id.to_string(),
        json!({
            "workflow_id": workflow_id,
            "resolved_by": &body.resolved_by,
            "notes": &body.notes,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({
        "resolved": true,
        "violation_id": violation_id,
        "resolved_by": body.resolved_by,
    })))
}

// ---------------------------------------------------------------------------
// Contract validation (called from workflow_state.rs on creation)
// ---------------------------------------------------------------------------

/// Validate that a contract is well-formed before a workflow starts.
pub fn validate_contract(contract: &Value) -> Result<WorkflowContract, String> {
    let parsed: WorkflowContract = serde_json::from_value(contract.clone())
        .map_err(|e| format!("Invalid contract structure: {e}"))?;

    if parsed.goal.trim().is_empty() {
        return Err("Contract must declare a goal".into());
    }

    for risk in &parsed.risks {
        if risk.id.is_empty() || risk.description.is_empty() {
            return Err(format!("Risk '{}' must have id and description", risk.id));
        }
        match risk.severity.as_str() {
            "high" | "medium" | "low" => {}
            other => {
                return Err(format!(
                    "Invalid risk severity '{}' for risk '{}'",
                    other, risk.id
                ));
            }
        }
    }

    for ac in &parsed.abort_conditions {
        if ac.id.is_empty() || ac.condition.is_empty() {
            return Err(format!(
                "Abort condition '{}' must have id and condition",
                ac.id
            ));
        }
    }

    Ok(parsed)
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Check if a metric value violates a threshold.
/// Convention: violation = metric >= threshold (for numeric), or metric == threshold (for bool/string).
fn check_threshold_violated(metric: &Value, threshold: Option<&Value>) -> bool {
    let Some(thresh) = threshold else {
        // No threshold means "any truthy value triggers abort"
        return match metric {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().map(|f| f > 0.0).unwrap_or(false),
            Value::String(s) => !s.is_empty() && s != "0" && s != "false",
            Value::Null => false,
            _ => true,
        };
    };

    // Numeric comparison: metric >= threshold
    if let (Some(m), Some(t)) = (metric.as_f64(), thresh.as_f64()) {
        return m >= t;
    }

    // Boolean: metric matches threshold
    if let (Some(m), Some(t)) = (metric.as_bool(), thresh.as_bool()) {
        return m == t;
    }

    // String equality
    if let (Some(m), Some(t)) = (metric.as_str(), thresh.as_str()) {
        return m == t;
    }

    false
}

/// High-severity risks are always relevant. Medium/low depend on phase.
fn is_risk_relevant_to_phase(severity: &str, phase: &str) -> bool {
    match severity {
        "high" => true,
        "medium" => matches!(phase, "executing" | "reviewing" | "awaiting_human"),
        "low" => matches!(phase, "reviewing"),
        _ => false,
    }
}

#[derive(Debug, sqlx::FromRow)]
struct WorkflowRow {
    company_id: Uuid,
    phase: String,
    contract: Value,
    created_at: DateTime<Utc>,
    tool_call_count: i64,
}

fn require_pool(st: &ConsoleState) -> Result<&PgPool, (StatusCode, Json<Value>)> {
    st.company_db.as_ref().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Company OS database not configured" })),
        )
    })
}

async fn ensure_workflow_company(
    pool: &PgPool,
    workflow_id: Uuid,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM company_workflow_states WHERE id = $1 AND company_id = $2",
    )
    .bind(workflow_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    if exists.is_some() {
        Ok(())
    } else {
        Err(not_found("workflow not found"))
    }
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

fn not_found(msg: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg })))
}
