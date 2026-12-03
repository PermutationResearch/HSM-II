//! Durable workflow-node attempts over canonical Company OS tasks and runs.
//!
//! The database owns frame mutation and the canonical run event stream. This
//! module only projects frames and lowers a validated immutable definition to
//! the next deterministic sequential admission; it is not another scheduler.

use std::collections::BTreeMap;

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use company_os_api::workflow_selector::{
    resolve_workflow_node, WorkflowAdapterDescriptor, WorkflowNodeSelectorRequest,
};
use company_os_core::{
    wait_condition::{WaitPredicateKind, WaitSchedule},
    workflow_definition::{compile_workflow_markdown, WorkflowNodeKind},
    workflow_frame::{
        next_loop_decision, next_parallel_decision, next_sequential_decision,
        plan_sequential_workflow, CompositionHardStop, LoopDecision, ParallelDecision,
        PlannedWorkflowNode, SequentialDecision, SequentialNodeDirective, SequentialPlanError,
        WorkflowFrameStatus,
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

mod composition;
mod lowering;
#[cfg(test)]
mod tests;

const FRAME_SCHEMA: &str = "hsm.company_os.workflow_frames.v1";
const MUTATION_SCOPE: &str = super::work_package_governance::SCOPE_TASKS;
const DECISION_ENVELOPE_SCHEMA: &str = "hsm.company_os.human_decision_envelope.v1";
const DECISION_CHANNEL_DESKTOP: &str = "company_os_desktop";

pub(super) fn build_workflow_decision_envelope(
    task_id: Uuid,
    frame_id: Uuid,
    node_id: &str,
    authority: &str,
    when: &str,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Value {
    let subject = json!({
        "type": "workflow_node",
        "task_id": task_id,
        "workflow_frame_id": frame_id,
        "workflow_node_id": node_id,
    });
    let presentation = json!([
        {"kind":"headline","label":"Decision","text":format!("Approve workflow node {node_id}?")},
        {"kind":"fact","label":"Required authority","text":authority},
        {"kind":"fact","label":"Decision point","text":when},
        {"kind":"warning","label":"Effect","text":"Company OS will record this choice and resume or stop the waiting workflow."}
    ]);
    let choices = json!([
        {"id":"approved","label":"Approve","effect":"Authorize Company OS to continue this workflow node."},
        {"id":"rejected","label":"Reject","effect":"Refuse the action and wake Company OS to settle the rejected path."}
    ]);
    let mut envelope = json!({
        "schema": DECISION_ENVELOPE_SCHEMA,
        "presentation_revision": 1,
        "subject": subject,
        "presentation": presentation,
        "choices": choices,
        "audience": ["authorized_human", authority],
        "allowed_channels": [DECISION_CHANNEL_DESKTOP, "company_console", "company_os_api"],
        "expires_at": expires_at,
    });
    let subject_digest = super::event_signatures::payload_digest(&envelope["subject"]);
    let presentation_digest = super::event_signatures::payload_digest(&envelope["presentation"]);
    let request_digest = super::event_signatures::payload_digest(&envelope);
    envelope["digests"] = json!({
        "subject": subject_digest,
        "presentation": presentation_digest,
        "request": request_digest,
    });
    envelope
}

/// Convert the already-registered canonical execution lanes into the
/// provider-neutral descriptor vocabulary used by workflow policies.  This
/// is observational metadata for the frame; it does not dispatch or bypass
/// the existing worker controller.
pub(super) fn workflow_node_selector_evidence(
    node: &PlannedWorkflowNode,
    execution_policy: &company_os_core::workflow_definition::NodeExecutionPolicy,
) -> Result<Value, ApiError> {
    let adapters = super::execution_controller::list_backends()
        .into_iter()
        .map(|backend| {
            let (adapter_class, aliases, profiles, priority): (&str, &[&str], &[&str], u16) =
                match backend.id.as_str() {
                    "hsm_native_worker" => (
                        "native",
                        &["coding", "review"],
                        &["auto", "standard", "reviewer", "review", "frontier"],
                        10,
                    ),
                    "rlm_repl" => ("rlm", &["coding"], &["auto", "deep_code"], 20),
                    "remote_daemon" => ("remote", &["coding"], &["auto", "standard"], 30),
                    _ => ("unknown", &[], &[], u16::MAX),
                };
            let mut descriptor = WorkflowAdapterDescriptor::new(
                backend.id,
                adapter_class,
                profiles.iter().copied(),
                priority,
            );
            descriptor.aliases = aliases.iter().map(|value| (*value).to_owned()).collect();
            descriptor.available = backend.available;
            descriptor
        })
        .collect::<Vec<_>>();
    let request = WorkflowNodeSelectorRequest {
        node_id: node.node_id.clone(),
        node_kind: node.node_kind,
        execution_policy: execution_policy.clone(),
    };
    resolve_workflow_node(&request, &adapters)
        .map(|resolution| resolution.executor_evidence())
        .map_err(|error| {
            conflict(json!({
                "error": "workflow node adapter selection refused",
                "code": "workflow_node_selector_refused",
                "node_id": node.node_id,
                "reason": error.to_string(),
            }))
        })
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames",
            get(list_frames),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/workflow-frames/admit-next",
            post(admit_next),
        )
        .route(
            "/api/company/companies/:company_id/workflow-approvals",
            get(list_approvals),
        )
        .route(
            "/api/company/companies/:company_id/workflow-approvals/:approval_id/decision",
            post(decide_approval),
        )
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmitNextBody {
    workflow_definition_version_id: Uuid,
    #[serde(default)]
    input_digest: Option<String>,
    #[serde(default)]
    deadline_seconds: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct WorkflowBinding {
    task_id: Uuid,
    definition_id: Uuid,
    definition_version_id: Uuid,
    definition_version: i32,
    definition_hash: String,
    source_text: String,
}

#[derive(sqlx::FromRow)]
struct LatestFrameState {
    node_id: String,
    status: String,
}

#[derive(sqlx::FromRow)]
struct FrameCheckpoint {
    id: Uuid,
    status: String,
    node_task_id: Option<Uuid>,
    wait_condition_id: Option<Uuid>,
    approval_request_id: Option<Uuid>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalDecisionBody {
    decision: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    request_digest: Option<String>,
    #[serde(default)]
    presentation_digest: Option<String>,
    #[serde(default)]
    subject_digest: Option<String>,
    #[serde(default)]
    presentation_revision: Option<i64>,
    #[serde(default)]
    source_channel: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ApprovalDecisionRow {
    status: String,
    requested_by: Option<String>,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    authority: String,
    dri_actor: Option<String>,
    request_payload: SqlxJson<Value>,
    workflow_run_id: Uuid,
    workflow_task_id: Uuid,
    frame_id: Uuid,
    workflow_definition_version_id: Uuid,
    node_id: String,
    attempt: i32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn begin_read(
    state: &ConsoleState,
    company_id: Uuid,
) -> Result<Transaction<'_, Postgres>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)
}

async fn begin_write<'a>(
    state: &'a ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
) -> Result<(Transaction<'a, Postgres>, String, Value), ApiError> {
    begin_write_with_scope(state, headers, admission, company_id, MUTATION_SCOPE).await
}

async fn begin_write_with_scope<'a>(
    state: &'a ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
    scope: &str,
) -> Result<(Transaction<'a, Postgres>, String, Value), ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope).await?;
    let (actor, governance) =
        super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, scope)
            .await?;
    Ok((tx, actor, governance))
}

async fn list_frames(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = begin_read(&state, company_id).await?;
    let run_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2)")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !run_exists {
        return Err(not_found("run not found"));
    }
    let frames: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT COALESCE(
               jsonb_agg(to_jsonb(frame) ORDER BY frame.node_order, frame.attempt),
               '[]'::jsonb
           )
           FROM company_workflow_frames frame
           WHERE frame.company_id=$1 AND frame.workflow_run_id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": FRAME_SCHEMA,
        "company_id": company_id,
        "run_id": run_id,
        "frames": frames.0,
    })))
}

fn safe_decision_envelope(request_payload: &Value) -> Option<Value> {
    let envelope = request_payload.get("decision_envelope")?;
    if envelope.get("schema").and_then(Value::as_str) != Some(DECISION_ENVELOPE_SCHEMA) {
        return None;
    }
    let digests = envelope.get("digests")?;
    let stored_subject = digests.get("subject").and_then(Value::as_str)?;
    let stored_presentation = digests.get("presentation").and_then(Value::as_str)?;
    let stored_request = digests.get("request").and_then(Value::as_str)?;
    let computed_subject = super::event_signatures::payload_digest(envelope.get("subject")?);
    let computed_presentation =
        super::event_signatures::payload_digest(envelope.get("presentation")?);
    let mut unsigned = envelope.clone();
    unsigned.as_object_mut()?.remove("digests");
    let computed_request = super::event_signatures::payload_digest(&unsigned);
    if stored_subject != computed_subject
        || stored_presentation != computed_presentation
        || stored_request != computed_request
    {
        return None;
    }
    Some(json!({
        "schema": envelope.get("schema"),
        "presentation_revision": envelope.get("presentation_revision"),
        "subject": envelope.get("subject"),
        "presentation": envelope.get("presentation"),
        "choices": envelope.get("choices"),
        "audience": envelope.get("audience"),
        "allowed_channels": envelope.get("allowed_channels"),
        "expires_at": envelope.get("expires_at"),
        "digests": envelope.get("digests"),
    }))
}

fn safe_decision_receipt(request_payload: &Value) -> Option<Value> {
    let receipt = request_payload.get("decision_receipt")?;
    if receipt.get("schema").and_then(Value::as_str)
        != Some("hsm.company_os.workflow_decision_receipt.v1")
    {
        return None;
    }
    Some(json!({
        "schema": receipt.get("schema"),
        "approval_request_id": receipt.get("approval_request_id"),
        "workflow_run_id": receipt.get("workflow_run_id"),
        "workflow_frame_id": receipt.get("workflow_frame_id"),
        "event_id": receipt.get("event_id"),
        "event_seq": receipt.get("event_seq"),
        "decision": receipt.get("decision"),
        "decided_by": receipt.get("decided_by"),
        "decided_at": receipt.get("decided_at"),
        "source_channel": receipt.get("source_channel"),
        "idempotency_key": receipt.get("idempotency_key"),
        "decision_binding": receipt.get("decision_binding"),
    }))
}

async fn list_approvals(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ApprovalListQuery>,
) -> Result<Json<Value>, ApiError> {
    let normalized_status = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    if normalized_status
        .as_deref()
        .is_some_and(|value| !matches!(value, "pending" | "approved" | "rejected" | "expired"))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"status must be pending, approved, rejected, or expired"})),
        ));
    }
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).clamp(0, 10_000);
    let mut tx = begin_read(&state, company_id).await?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let total: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_approval_requests
           WHERE company_id=$1 AND ($2::text IS NULL OR status=$2)"#,
    )
    .bind(company_id)
    .bind(normalized_status.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let rows = sqlx::query(
        r#"SELECT approval.id,approval.risk_domain,approval.risk_level,
                  approval.action_type,approval.subject_type,approval.subject_id,
                  approval.policy_reason,approval.status,approval.requested_by,
                  approval.decided_by,approval.decided_at,approval.expires_at,
                  approval.created_at,approval.updated_at,approval.request_payload,
                  frame.workflow_run_id,frame.workflow_task_id,frame.id AS frame_id,
                  frame.node_id,frame.attempt
             FROM company_approval_requests approval
             LEFT JOIN company_workflow_frames frame
               ON frame.company_id=approval.company_id
              AND frame.approval_request_id=approval.id
            WHERE approval.company_id=$1
              AND ($2::text IS NULL OR approval.status=$2)
            ORDER BY CASE WHEN approval.status='pending' THEN 0 ELSE 1 END,
                     approval.created_at DESC,approval.id DESC
            LIMIT $3 OFFSET $4"#,
    )
    .bind(company_id)
    .bind(normalized_status.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let approvals = rows
        .into_iter()
        .map(|row| {
            let request_payload: SqlxJson<Value> = row.get("request_payload");
            let envelope = safe_decision_envelope(&request_payload.0);
            let envelope_subject = envelope.as_ref().and_then(|value| value.get("subject"));
            let workflow_task_id = row
                .get::<Option<Uuid>, _>("workflow_task_id")
                .map(|value| value.to_string())
                .or_else(|| {
                    envelope_subject
                        .and_then(|value| value.get("task_id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            let frame_id = row
                .get::<Option<Uuid>, _>("frame_id")
                .map(|value| value.to_string())
                .or_else(|| {
                    envelope_subject
                        .and_then(|value| value.get("workflow_frame_id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
            let workflow_node_id = row.get::<Option<String>, _>("node_id").or_else(|| {
                envelope_subject
                    .and_then(|value| value.get("workflow_node_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
            let classification = if envelope.is_some() {
                "verifiable"
            } else {
                "legacy_unverifiable"
            };
            json!({
                "id": row.get::<Uuid, _>("id"),
                "company_id": company_id,
                "risk_domain": row.get::<String, _>("risk_domain"),
                "risk_level": row.get::<String, _>("risk_level"),
                "action_type": row.get::<String, _>("action_type"),
                "subject_type": row.get::<String, _>("subject_type"),
                "subject_id": row.get::<String, _>("subject_id"),
                "policy_reason": row.get::<Option<String>, _>("policy_reason"),
                "status": row.get::<String, _>("status"),
                "requested_by": row.get::<Option<String>, _>("requested_by"),
                "decided_by": row.get::<Option<String>, _>("decided_by"),
                "decided_at": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("decided_at"),
                "expires_at": row.get::<Option<chrono::DateTime<chrono::Utc>>, _>("expires_at"),
                "created_at": row.get::<chrono::DateTime<chrono::Utc>, _>("created_at"),
                "updated_at": row.get::<chrono::DateTime<chrono::Utc>, _>("updated_at"),
                "authority": request_payload.0.get("authority").and_then(Value::as_str),
                "when": request_payload.0.get("when").and_then(Value::as_str),
                "workflow": {
                    "run_id": row.get::<Option<Uuid>, _>("workflow_run_id"),
                    "task_id": workflow_task_id,
                    "frame_id": frame_id,
                    "node_id": workflow_node_id,
                    "attempt": row.get::<Option<i32>, _>("attempt"),
                },
                "decision_contract": {
                    "classification": classification,
                    "verification_supported": envelope.is_some(),
                    "envelope": envelope,
                },
                "decision_receipt": safe_decision_receipt(&request_payload.0),
            })
        })
        .collect::<Vec<_>>();
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": "hsm.company_os.workflow_approvals.v1",
        "company_id": company_id,
        "approvals": approvals,
        "page": {
            "limit": limit,
            "offset": offset,
            "total": total,
            "next_offset": if offset + limit < total { Some(offset + limit) } else { None },
        },
    })))
}

async fn admit_next(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AdmitNextBody>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, actor, governance) = begin_write(&state, &headers, &admission, company_id).await?;
    let binding = load_binding(
        &mut tx,
        company_id,
        run_id,
        body.workflow_definition_version_id,
    )
    .await?;
    let compiled = compile_workflow_markdown(&binding.source_text).map_err(|diagnostics| {
        conflict(json!({
            "error": "stored workflow source no longer compiles",
            "code": "workflow_definition_compile_drift",
            "diagnostics": diagnostics,
        }))
    })?;
    if compiled.content_hash() != binding.definition_hash
        || i32::try_from(compiled.definition().version()).ok() != Some(binding.definition_version)
    {
        return Err(conflict(json!({
            "error": "stored workflow source does not match its immutable catalog identity",
            "code": "workflow_definition_identity_drift",
        })));
    }
    let plan = plan_sequential_workflow(compiled.definition()).map_err(plan_error)?;
    let latest = latest_frame_states(&mut tx, company_id, run_id).await?;
    let decision = next_sequential_decision(&plan, &latest);

    let (decision_name, node, retry) = match decision {
        SequentialDecision::AdmitFirstAttempt(node) => ("admit_first_attempt", node, false),
        SequentialDecision::ResumeExisting(node) => ("resume_existing", node, false),
        SequentialDecision::AdmitRetryAttempt(node) => ("admit_retry_attempt", node, true),
        SequentialDecision::Blocked { node, status } => {
            return Err(conflict(json!({
                "error": "workflow is blocked by a cancelled frame",
                "code": "workflow_frame_cancelled",
                "node_id": node.node_id,
                "status": status.as_str(),
            })));
        }
        SequentialDecision::Complete => {
            let (root_run_status, root_task_state): (String, String) = sqlx::query_as(
                r#"SELECT run.status,task.state
                   FROM agent_runs run
                   JOIN tasks task
                     ON task.company_id=run.company_id AND task.id=run.task_id
                   WHERE run.company_id=$1 AND run.id=$2"#,
            )
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
            super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                "workflow_frame_admit_next",
                "agent_run",
                &run_id.to_string(),
                json!({
                    "schema": "hsm.company_os.workflow_frame_admit_next.v1",
                    "run_id": run_id,
                    "definition_version_id": binding.definition_version_id,
                    "decision": "complete",
                    "root_run_status": root_run_status,
                    "root_task_state": root_task_state,
                }),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(internal)?;
            return Ok(Json(json!({
                "schema": FRAME_SCHEMA,
                "company_id": company_id,
                "run_id": run_id,
                "definition_version_id": binding.definition_version_id,
                "definition_hash": binding.definition_hash,
                "decision": "complete",
                "complete": true,
                "terminal_handoff": {
                    "owner": "canonical_execution_lane",
                    "run_status": root_run_status,
                    "task_state": root_task_state,
                    "next_legal_action": "settle_root_run_via_canonical_execution_lane",
                },
            })));
        }
    };

    let (producer_actor, reviewer_actor) =
        frame_actors(&mut tx, company_id, run_id, node, &actor).await?;
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT company_workflow_frame_admit(
               $1,$2,$3,$4,$5,$6,NULL,$7,$8,$9
           )"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(binding.definition_version_id)
    .bind(&node.node_id)
    .bind(node_kind_name(node.node_kind))
    .bind(i32::try_from(node.node_order).map_err(|_| {
        conflict(json!({"error": "workflow node order exceeds the persistence range"}))
    })?)
    .bind(body.input_digest.as_deref())
    .bind(producer_actor.as_deref())
    .bind(reviewer_actor.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(frame_database_error)?;
    let frame_id = admitted
        .0
        .get("frame")
        .and_then(|frame| frame.get("id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| internal_message("frame admission returned no frame identity".into()))?;
    let progress = lowering::progress_frame_tx(
        &mut tx,
        company_id,
        run_id,
        binding.task_id,
        frame_id,
        node,
        &actor,
        body.deadline_seconds,
        compiled
            .definition()
            .budgets()
            .and_then(|budgets| budgets.max_spend_micros()),
    )
    .await?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_frame_admit_next",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "hsm.company_os.workflow_frame_admit_next.v1",
            "run_id": run_id,
            "task_id": binding.task_id,
            "definition_version_id": binding.definition_version_id,
            "definition_hash": binding.definition_hash,
            "decision": decision_name,
            "retry": retry,
            "frame_id": frame_id,
            "admission": admitted.0,
            "progress": progress,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": FRAME_SCHEMA,
        "company_id": company_id,
        "run_id": run_id,
        "task_id": binding.task_id,
        "definition_id": binding.definition_id,
        "definition_version_id": binding.definition_version_id,
        "definition_hash": binding.definition_hash,
        "decision": decision_name,
        "retry": retry,
        "node": node,
        "admission": admitted.0,
        "progress": progress,
        "governance": governance,
    })))
}

/// Who may decide a workflow approval. `dri` accepts the task's DRI by name or
/// an owner/admin; any other authority names an actor or a role. A decision is
/// a human act: a model-driven principal never decides, whether named as DRI,
/// named as the authority itself, or holding a matching role. This agrees with
/// the human-only-decider trigger (migration 20261001100000) on
/// `company_approval_requests`; `decide_approval` refuses such a principal
/// before this check, with its own reason code.
fn workflow_approval_authority_allowed(
    authority: &str,
    actor: &str,
    dri_actor: Option<&str>,
    active_role: Option<&str>,
    model_backed: bool,
) -> bool {
    use super::separate_verifier::normalize_actor;
    if model_backed {
        return false;
    }
    let actor = normalize_actor(actor);
    let role = active_role.map(normalize_actor).unwrap_or_default();
    let authority = normalize_actor(authority);
    let is_privileged = |name: &str| matches!(name, "owner" | "admin");
    if authority == "dri" {
        dri_actor.is_some_and(|dri| normalize_actor(dri) == actor) || is_privileged(role.as_str())
    } else {
        // A blank authority must not match an actor without an active role.
        !authority.is_empty() && (actor == authority || role == authority)
    }
}

async fn record_workflow_approval_admission_refusal(
    state: &ConsoleState,
    company_id: Uuid,
    approval_id: Uuid,
    actor: &str,
    refusal: &ApiError,
) {
    let mut read_tx = match begin_read(state, company_id).await {
        Ok(tx) => tx,
        Err(error) => {
            tracing::warn!(%company_id, %approval_id, error=?error, "workflow refusal task lookup failed");
            return;
        }
    };
    let task_id: Option<Uuid> = match sqlx::query_scalar(
        r#"SELECT frame.workflow_task_id FROM company_workflow_frames frame
             JOIN company_approval_requests approval
               ON approval.company_id=frame.company_id AND approval.id=frame.approval_request_id
            WHERE frame.company_id=$1 AND frame.approval_request_id=$2
              AND approval.request_payload ? 'workflow_frame_id'"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_optional(&mut *read_tx)
    .await
    {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(%company_id, %approval_id, %error, "workflow refusal task lookup failed");
            return;
        }
    };
    if let Err(error) = read_tx.rollback().await {
        tracing::warn!(%company_id, %approval_id, %error, "workflow refusal read rollback failed");
    }
    let Some(task_id) = task_id else {
        return;
    };
    let reason = refusal
        .1
         .0
        .get("code")
        .or_else(|| refusal.1 .0.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("refused");
    super::execution_log::append_fire_and_forget(
        state
            .company_db
            .as_ref()
            .expect("begin_read requires a database"),
        task_id,
        company_id,
        "dispatch_refused",
        actor,
        json!({"reason":reason,"approval_request_id":approval_id,
            "http_status":refusal.0.as_u16(),"detail":refusal.1 .0.clone()}),
    )
    .await;
}

async fn decide_approval(
    State(state): State<ConsoleState>,
    Path((company_id, approval_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ApprovalDecisionBody>,
) -> Result<Json<Value>, ApiError> {
    let decision = body.decision.trim().to_ascii_lowercase();
    if !matches!(decision.as_str(), "approved" | "rejected") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "decision must be approved or rejected"})),
        ));
    }
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(super::work_package_governance::redact_text);
    if reason.as_ref().is_some_and(|value| value.len() > 4_000) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "approval reason exceeds 4000 characters"})),
        ));
    }
    let admission_result = begin_write_with_scope(
        &state,
        &headers,
        &admission,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await;
    let (mut tx, actor, governance) = match admission_result {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                record_workflow_approval_admission_refusal(
                    &state,
                    company_id,
                    approval_id,
                    &admission.actor,
                    &refusal,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let row: Option<ApprovalDecisionRow> = sqlx::query_as(
        r#"SELECT approval.status,approval.requested_by,approval.expires_at,
                  approval.request_payload->>'authority' AS authority,
                  task.owner_persona AS dri_actor,approval.request_payload,
                  frame.workflow_run_id,frame.workflow_task_id,frame.id AS frame_id,
                  frame.workflow_definition_version_id,frame.node_id,frame.attempt
               FROM company_approval_requests approval
               JOIN company_workflow_frames frame
                 ON frame.company_id=approval.company_id
                AND frame.approval_request_id=approval.id
               JOIN tasks task
                 ON task.company_id=frame.company_id
                AND task.id=frame.workflow_task_id
               WHERE approval.company_id=$1 AND approval.id=$2
                 AND approval.request_payload ? 'workflow_frame_id'
               FOR UPDATE OF approval"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(row) = row else {
        return Err(not_found("workflow approval request not found"));
    };
    let decision_binding = verify_decision_envelope(&body, &row.request_payload.0, &decision)?;
    if row.status != "pending" {
        if let Some(receipt) = row.request_payload.0.get("decision_receipt") {
            let same_idempotency_key = body.idempotency_key.as_deref().is_some_and(|key| {
                receipt.get("idempotency_key").and_then(Value::as_str) == Some(key)
            });
            let same_payload = receipt.get("decision").and_then(Value::as_str)
                == Some(decision.as_str())
                && receipt.get("decided_by").and_then(Value::as_str) == Some(actor.as_str())
                && receipt.get("reason") == Some(&json!(reason.clone()))
                && receipt.get("decision_binding")
                    == Some(&decision_binding.clone().unwrap_or(Value::Null));
            if same_idempotency_key && same_payload {
                return Ok(Json(json!({
                    "schema": FRAME_SCHEMA,
                    "approval_request_id": approval_id,
                    "status": row.status,
                    "receipt": receipt,
                    "idempotent_replay": true,
                    "governance": governance,
                })));
            }
            if same_idempotency_key {
                return Err(conflict(json!({
                    "error": "workflow approval idempotency key was reused with a different payload",
                    "code": "workflow_approval_idempotency_conflict",
                    "status": row.status,
                })));
            }
        }
        return Err(conflict(json!({
            "error": "workflow approval request is already decided",
            "status": row.status,
        })));
    }
    if row
        .expires_at
        .is_some_and(|expiry| expiry <= chrono::Utc::now())
    {
        return Err(conflict(
            json!({"error": "workflow approval request has expired"}),
        ));
    }
    if let Some(requested_by) = row.requested_by.as_deref() {
        super::separate_verifier::require_distinct_verifier(
            &actor,
            requested_by,
            "workflow approval",
        )?;
    }
    // A decision is a human act. The human-only-decider trigger would refuse
    // the decision write below as well, but as a 500; refuse here as a
    // governed 403 with a receipt. The classification follows agent rows,
    // runtime bindings, run identities and the authenticating token.
    let decider_is_model_driven =
        super::agent_oversight::principal_is_model_driven_tx(&mut tx, company_id, &actor)
            .await
            .map_err(internal)?;
    if decider_is_model_driven {
        let refusal = super::agent_oversight::decider_not_human();
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %approval_id, %error, "workflow approval refusal rollback failed");
        }
        super::execution_log::append_fire_and_forget(
            state
                .company_db
                .as_ref()
                .expect("begin_write requires a database"),
            row.workflow_task_id,
            company_id,
            "dispatch_refused",
            &actor,
            json!({
                "reason": super::agent_oversight::REASON_DECIDER_NOT_HUMAN,
                "approval_request_id": approval_id,
                "http_status": StatusCode::FORBIDDEN.as_u16(),
                "detail": refusal.1 .0.clone(),
            }),
        )
        .await;
        return Err(refusal);
    }
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(internal)?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %approval_id, %error, "workflow approval human-identity refusal rollback failed");
        }
        super::execution_log::append_fire_and_forget(
            state
                .company_db
                .as_ref()
                .expect("begin_write requires a database"),
            row.workflow_task_id,
            company_id,
            "dispatch_refused",
            &actor,
            json!({
                "reason": "approval_human_membership_required",
                "approval_request_id": approval_id,
                "http_status": StatusCode::FORBIDDEN.as_u16(),
                "detail": refusal.1 .0.clone(),
            }),
        )
        .await;
        return Err(refusal);
    };
    // The role counts only while the agent is active; model_backed holds for
    // any status so an inactive model-backed row cannot pass by name either.
    let standing: Option<(Option<String>, bool)> = sqlx::query_as(
        r#"SELECT CASE WHEN status='active' THEN role END, adapter_type IS NOT NULL
           FROM company_agents WHERE company_id=$1 AND name=$2"#,
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let (_, model_backed) = standing.unwrap_or((None, false));
    let active_role = Some(human_authority.role.as_str());
    let authority_allowed = workflow_approval_authority_allowed(
        &row.authority,
        &actor,
        row.dri_actor.as_deref(),
        active_role.as_deref(),
        model_backed || decider_is_model_driven,
    );
    if !authority_allowed {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "workflow_approval_authority_required",
                "authority": row.authority,
                "actor": actor.clone(),
            })),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %approval_id, %error, "workflow approval refusal rollback failed");
        }
        super::execution_log::append_fire_and_forget(
            state
                .company_db
                .as_ref()
                .expect("begin_write requires a database"),
            row.workflow_task_id,
            company_id,
            "dispatch_refused",
            &actor,
            json!({
                "reason": "workflow_approval_authority_required",
                "approval_request_id": approval_id,
                "http_status": StatusCode::FORBIDDEN.as_u16(),
                "detail": refusal.1 .0.clone(),
            }),
        )
        .await;
        return Err(refusal);
    }
    let active_wait: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT wait.id
             FROM run_wait_conditions wait
             JOIN company_workflow_frames frame
               ON frame.company_id=wait.company_id
              AND frame.wait_condition_id=wait.id
              AND frame.workflow_run_id=wait.run_id
            WHERE frame.company_id=$1
              AND frame.id=$2
              AND frame.approval_request_id=$3
              AND frame.workflow_run_id=$4
            FOR UPDATE OF wait"#,
    )
    .bind(company_id)
    .bind(row.frame_id)
    .bind(approval_id)
    .bind(row.workflow_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    if active_wait.is_none() {
        return Err(conflict(json!({
            "error": "workflow approval wait is no longer active",
            "code": "workflow_approval_wait_not_active",
        })));
    }
    let decided_at = chrono::Utc::now();
    let event = super::run_execution_events::append_workflow_tx(
        &mut tx,
        row.workflow_run_id,
        company_id,
        Some(row.workflow_task_id),
        &super::run_execution_events::AppendRunEventBody {
            event_type: "workflow_approval_decided".into(),
            phase: Some("approval".into()),
            lane: Some("human".into()),
            backend: None,
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({
                "approval_request_id": approval_id,
                "decision": decision,
                "reason": reason.clone(),
                "decided_by": actor,
                "source_channel": body.source_channel.clone(),
                "idempotency_key": body.idempotency_key.clone(),
                "decision_binding": decision_binding.clone(),
                "human_authority": {
                    "principal_token_id": human_authority.token_id,
                    "membership_id": human_authority.membership_id,
                    "human_identity_id": human_authority.human_identity_id,
                    "role": human_authority.role,
                },
            })),
        },
        &super::run_execution_events::WorkflowEventIdentity {
            frame_id: row.frame_id,
            definition_version_id: row.workflow_definition_version_id,
            node_id: row.node_id.clone(),
            attempt: row.attempt,
        },
    )
    .await
    .map_err(internal)?;
    let receipt = json!({
        "schema": "hsm.company_os.workflow_decision_receipt.v1",
        "approval_request_id": approval_id,
        "workflow_run_id": row.workflow_run_id,
        "workflow_frame_id": row.frame_id,
        "event_id": event.id,
        "event_seq": event.event_seq,
        "decision": decision,
        "reason": reason,
        "decided_by": actor,
        "decided_at": decided_at,
        "source_channel": body.source_channel.clone(),
        "idempotency_key": body.idempotency_key.clone(),
        "decision_binding": decision_binding,
        "human_authority": {
            "principal_token_id": human_authority.token_id,
            "membership_id": human_authority.membership_id,
            "human_identity_id": human_authority.human_identity_id,
            "role": human_authority.role,
        },
    });
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status=$3,decided_by=$4,decided_at=$5,
               request_payload=jsonb_set(request_payload,'{decision_receipt}',$6,true),
               updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(&decision)
    .bind(&actor)
    .bind(decided_at)
    .bind(SqlxJson(receipt.clone()))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let updated_wait = sqlx::query(
        r#"UPDATE run_wait_conditions wait
              SET run_generation=$3,
                  next_evaluation_at=clock_timestamp(),
                  deadline_at=CASE WHEN $4='rejected'
                                   THEN clock_timestamp()
                                   ELSE wait.deadline_at END,
                  updated_at=clock_timestamp()
             FROM company_workflow_frames frame
            WHERE frame.company_id=$1
              AND frame.approval_request_id=$2
              AND frame.workflow_run_id=wait.run_id
              AND wait.company_id=frame.company_id
              AND wait.id=frame.wait_condition_id"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(event.event_seq)
    .bind(&decision)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    if updated_wait.rows_affected() != 1 {
        return Err(conflict(json!({
            "error": "workflow approval wait is no longer active",
            "code": "workflow_approval_wait_not_active",
        })));
    }
    if let Err(error) = super::work_wake::wake_in_tx(&mut tx, super::work_wake::WAIT_POLLER).await {
        tracing::warn!(
            target: "hsm_workflow_frames",
            %approval_id,
            "could not wake wait poller after workflow approval decision: {error}"
        );
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "workflow_approval_decided",
        "workflow_approval_request",
        &approval_id.to_string(),
        json!({
            "schema": "hsm.company_os.workflow_approval_governance_receipt.v1",
            "approval_request_id": approval_id,
            "workflow_run_id": row.workflow_run_id,
            "workflow_frame_id": row.frame_id,
            "event_id": event.id,
            "decision_receipt": receipt,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(json!({
        "schema": FRAME_SCHEMA,
        "approval_request_id": approval_id,
        "status": decision,
        "decided_by": actor,
        "receipt": receipt,
        "governance": governance,
    })))
}

fn verify_decision_envelope(
    body: &ApprovalDecisionBody,
    request_payload: &Value,
    decision: &str,
) -> Result<Option<Value>, ApiError> {
    let Some(envelope) = request_payload.get("decision_envelope") else {
        // Pending approvals created before the envelope contract remain
        // decidable through the legacy governed route.
        return Ok(None);
    };
    let invalid = |reason: &str| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"workflow_decision_envelope_mismatch","reason":reason})),
        )
    };
    if envelope.get("schema").and_then(Value::as_str) != Some(DECISION_ENVELOPE_SCHEMA) {
        return Err(invalid("unsupported envelope schema"));
    }
    let digests = envelope
        .get("digests")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("stored digests are missing"))?;
    let stored_subject = digests
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stored_presentation = digests
        .get("presentation")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stored_request = digests
        .get("request")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let computed_subject = super::event_signatures::payload_digest(&envelope["subject"]);
    let computed_presentation = super::event_signatures::payload_digest(&envelope["presentation"]);
    let mut unsigned = envelope.clone();
    unsigned
        .as_object_mut()
        .map(|object| object.remove("digests"));
    let computed_request = super::event_signatures::payload_digest(&unsigned);
    if stored_subject != computed_subject
        || stored_presentation != computed_presentation
        || stored_request != computed_request
    {
        return Err(invalid(
            "stored envelope failed canonical digest verification",
        ));
    }
    if body.subject_digest.as_deref() != Some(stored_subject)
        || body.presentation_digest.as_deref() != Some(stored_presentation)
        || body.request_digest.as_deref() != Some(stored_request)
    {
        return Err(invalid(
            "submitted digests do not match the displayed envelope",
        ));
    }
    if body.presentation_revision
        != envelope
            .get("presentation_revision")
            .and_then(Value::as_i64)
    {
        return Err(invalid("presentation revision changed"));
    }
    let channel = body
        .source_channel
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("source channel is required"))?;
    if !envelope["allowed_channels"]
        .as_array()
        .is_some_and(|channels| channels.iter().any(|value| value.as_str() == Some(channel)))
    {
        return Err(invalid("source channel is not allowed"));
    }
    if !envelope["choices"].as_array().is_some_and(|choices| {
        choices
            .iter()
            .any(|value| value["id"].as_str() == Some(decision))
    }) {
        return Err(invalid(
            "decision was not one of the displayed typed choices",
        ));
    }
    let idempotency_key = body
        .idempotency_key
        .as_deref()
        .filter(|value| !value.is_empty() && value.len() <= 128)
        .ok_or_else(|| invalid("bounded idempotency key is required"))?;
    Ok(Some(json!({
        "subject_digest": stored_subject,
        "presentation_digest": stored_presentation,
        "request_digest": stored_request,
        "presentation_revision": body.presentation_revision,
        "source_channel": channel,
        "idempotency_key": idempotency_key,
    })))
}

async fn load_binding(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    version_id: Uuid,
) -> Result<WorkflowBinding, ApiError> {
    sqlx::query_as::<_, WorkflowBinding>(
        r#"SELECT run.task_id, version.definition_id,
                  version.id AS definition_version_id,
                  version.version AS definition_version,
                  version.definition_hash, version.source_text
           FROM agent_runs run
           JOIN tasks task
             ON task.company_id=run.company_id AND task.id=run.task_id
           JOIN company_workflow_definition_versions version
             ON version.company_id=run.company_id AND version.id=$3
           WHERE run.company_id=$1 AND run.id=$2
             AND EXISTS (
                 SELECT 1 FROM jsonb_array_elements(task.capability_refs) ref
                 WHERE ref->>'kind'='workflow_definition'
                   AND ref->>'workflow_definition_version_id'=version.id::text
                   AND ref->>'content_hash'=version.definition_hash
             )"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(version_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| {
        not_found("task-bound run does not carry the exact immutable workflow definition")
    })
}

async fn latest_frame_states(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<BTreeMap<String, WorkflowFrameStatus>, ApiError> {
    let rows = sqlx::query_as::<_, LatestFrameState>(
        r#"SELECT DISTINCT ON (node_id) node_id,status
           FROM company_workflow_frames
           WHERE company_id=$1 AND workflow_run_id=$2
           ORDER BY node_id,attempt DESC"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    rows.into_iter()
        .map(|row| {
            WorkflowFrameStatus::parse(&row.status)
                .map(|status| (row.node_id, status))
                .ok_or_else(|| {
                    internal_message(format!(
                        "workflow frame carries unknown status {}",
                        row.status
                    ))
                })
        })
        .collect()
}

async fn frame_actors(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    node: &PlannedWorkflowNode,
    actor: &str,
) -> Result<(Option<String>, Option<String>), ApiError> {
    if node.node_kind != WorkflowNodeKind::Review {
        return Ok((Some(actor.to_owned()), None));
    }
    let producer: Option<String> = sqlx::query_scalar(
        r#"SELECT producer_actor
           FROM company_workflow_frames
           WHERE company_id=$1 AND workflow_run_id=$2
             AND node_kind='task' AND status='succeeded'
             AND producer_actor IS NOT NULL
           ORDER BY node_order DESC,attempt DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .flatten();
    let Some(producer) = producer else {
        return Err(conflict(json!({
            "error": "independent review requires a settled producer frame",
            "code": "workflow_review_missing_producer",
            "node_id": node.node_id,
        })));
    };
    let reviewer = match &node.directive {
        SequentialNodeDirective::Review {
            execution_policy, ..
        } => execution_policy
            .profile()
            .map(str::trim)
            .filter(|profile| !profile.is_empty() && *profile != "auto")
            .unwrap_or(actor),
        _ => actor,
    };
    let reviewer_exists: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM company_agents
               WHERE company_id=$1 AND name=$2 AND status='active'
           )"#,
    )
    .bind(company_id)
    .bind(reviewer)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    if !reviewer_exists {
        return Err(conflict(json!({
            "error": "workflow review profile does not resolve to an active company agent",
            "code": "workflow_reviewer_not_active",
            "reviewer": reviewer,
        })));
    }
    super::separate_verifier::require_distinct_verifier(
        reviewer,
        &producer,
        "workflow independent review",
    )?;
    Ok((Some(producer), Some(reviewer.to_owned())))
}

fn node_kind_name(kind: WorkflowNodeKind) -> &'static str {
    match kind {
        WorkflowNodeKind::Sequence => "sequence",
        WorkflowNodeKind::Task => "task",
        WorkflowNodeKind::Parallel => "parallel",
        WorkflowNodeKind::Loop => "loop",
        WorkflowNodeKind::Approval => "approval",
        WorkflowNodeKind::Review => "review",
        WorkflowNodeKind::Wait => "wait",
    }
}

fn plan_error(error: SequentialPlanError) -> ApiError {
    conflict(json!({
        "error": error.to_string(),
        "code": "workflow_plan_invalid",
    }))
}

fn frame_database_error(error: sqlx::Error) -> ApiError {
    let code = error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned());
    match code.as_deref() {
        Some("42501") => (
            StatusCode::FORBIDDEN,
            Json(json!({"error": error.to_string()})),
        ),
        Some("P0002") => not_found("workflow frame not found"),
        Some("23503" | "23505" | "23514" | "40001") => {
            conflict(json!({"error": error.to_string()}))
        }
        _ => internal(error),
    }
}

type ApiError = (StatusCode, Json<Value>);

fn not_found(message: &str) -> ApiError {
    (StatusCode::NOT_FOUND, Json(json!({"error": message})))
}

fn conflict(value: Value) -> ApiError {
    (StatusCode::CONFLICT, Json(value))
}

fn internal(error: sqlx::Error) -> ApiError {
    internal_message(error.to_string())
}

fn internal_message(message: String) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": message})),
    )
}
