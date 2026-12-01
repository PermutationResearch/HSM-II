//! Single-writer execution controller — routes task runs to registered backends.
//!
//! Supported backends: HSM native worker (default) and RLM REPL. The retired
//! `claude_harness`, `ax_harness`, and `remote_daemon` backends answer HTTP 410
//! so stored configuration and old clients get a clear refusal. The harness
//! sidecar itself is deleted; a one-shot startup reaper fails any harness run
//! a previous release left `running`.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use url::Url;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::adapter_protocol::{canonical_execution_backend, HSM_NATIVE_WORKER_ID};
use super::execution_log;
use super::no_db;

const HARNESS_OWNER_LEASE_EXPIRED_ERROR_CODE: &str = "harness_owner_lease_expired";

/// Fail harness runs a previous release left `running`. Nothing can start a
/// harness run any more, so one pass at startup drains them.
pub fn start_execution_controller_supervisor(state: ConsoleState) {
    let Some(pool) = state.company_db else {
        return;
    };
    tokio::spawn(async move {
        loop {
            match reconcile_expired_harness_runs(&pool).await {
                Ok(0) => break,
                Ok(reaped) => tracing::info!(
                    target: "hsm.execution_controller",
                    reaped,
                    "failed stale harness runs from a retired backend"
                ),
                Err(error) => {
                    tracing::warn!(
                        target: "hsm.execution_controller",
                        %error,
                        "stale harness run reconciliation failed"
                    );
                    break;
                }
            }
        }
    });
}

/// Registered execution backend (env + runtime daemons).
#[derive(Clone, Debug, Serialize)]
pub struct ExecutionBackendInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub available: bool,
    pub endpoint: Option<String>,
    pub notes: Option<String>,
}

/// Why `claude_harness` / `ax_harness` task execution answers 410. Shared with
/// the runtime console so the lane status cannot claim a usable sidecar lane.
pub(crate) const LEGACY_HARNESS_REFUSAL: &str =
    "legacy harness execution is isolated from Company task settlement";

pub fn list_backends() -> Vec<ExecutionBackendInfo> {
    vec![
        ExecutionBackendInfo {
            id: HSM_NATIVE_WORKER_ID.to_string(),
            label: "HSM native worker".to_string(),
            kind: "in_process".to_string(),
            available: true,
            endpoint: None,
            notes: Some(
                "POST /api/company/tasks/:id/execute-worker (default; native_hermes is accepted only for historical compatibility)"
                    .to_string(),
            ),
        },
        ExecutionBackendInfo {
            id: "rlm_repl".to_string(),
            label: "RLM REPL (executor + Company OS tools)".to_string(),
            kind: "executor_typescript".to_string(),
            available: true,
            endpoint: Some(format!(
                "{}/execute",
                std::env::var("HSM_EXECUTOR_URL")
                    .unwrap_or_else(|_| "http://127.0.0.1:3849".to_string())
                    .trim_end_matches('/')
            )),
            notes: Some(
                "POST /api/company/tasks/:id/execute-worker with backend=rlm_repl".to_string(),
            ),
        },
        ExecutionBackendInfo {
            id: "remote_daemon".to_string(),
            label: "Remote hsm-daemon (retired)".to_string(),
            kind: "retired".to_string(),
            available: false,
            endpoint: None,
            notes: Some(
                "Remote host execution is unavailable until it enters the canonical governed worker/external-adapter protocol"
                    .to_string(),
            ),
        },
    ]
}

#[derive(Debug, Deserialize)]
pub struct ControlledExecuteBody {
    /// `hsm_native_worker` | `rlm_repl` (native_hermes is a legacy alias)
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub skill_slug: Option<String>,
    #[serde(default)]
    pub ralph_iterations: Option<u8>,
    #[serde(default)]
    pub risk_level: Option<String>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/execution/registry",
            axum::routing::get(get_execution_registry),
        )
        .route(
            "/api/company/tasks/:task_id/execute",
            axum::routing::post(post_controlled_execute),
        )
        .route(
            company_os_api::http::EXECUTOR_ELICITATION_RESPONSE_PATH,
            axum::routing::post(post_executor_elicitation_response),
        )
}

/// `dispatch_state` of a pending elicitation whose response a human decided
/// and Company OS is delivering to the executor. Set in the claim transaction;
/// an item carrying any `dispatch_state` is never dispatched again.
const ELICITATION_DISPATCHING: &str = "dispatching";
/// `dispatch_state` of a claimed elicitation whose delivery or settlement
/// could not be proven. An operator reconciles it; nothing replays it.
const ELICITATION_REQUIRES_RECONCILIATION: &str = "requires_reconciliation";

fn elicitation_error(
    status: StatusCode,
    code: &'static str,
    message: &str,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "error": message, "code": code, "reason_code": code })),
    )
}

fn pending_interaction_items(meta: &Value) -> Vec<Value> {
    meta.get("pending_interactions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn is_pending_elicitation(item: &Value, resume_token: &str) -> bool {
    item.get("kind").and_then(Value::as_str) == Some("elicitation")
        && item.get("resume_token").and_then(Value::as_str) == Some(resume_token)
}

fn elicitation_dispatch_claimed_by(item: &Value, claim_receipt_id: Uuid) -> bool {
    item.get("dispatch_claim_receipt_id")
        .and_then(Value::as_str)
        == Some(claim_receipt_id.to_string().as_str())
}

/// The executor endpoint and control credential for one resume token. Resolved
/// before the claim commits, so a misconfigured host refuses without leaving
/// the pending item claimed.
fn executor_elicitation_target(
    resume_token: &str,
) -> Result<(Url, String), (StatusCode, Json<Value>)> {
    let control_token = std::env::var("HSM_EXECUTOR_CONTROL_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "executor control is not configured" })),
            )
        })?;
    let base_raw =
        std::env::var("HSM_EXECUTOR_URL").unwrap_or_else(|_| "http://127.0.0.1:3849".to_string());
    let mut endpoint =
        Url::parse(&format!("{}/", base_raw.trim_end_matches('/'))).map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "executor URL configuration is invalid" })),
            )
        })?;
    if !matches!(endpoint.scheme(), "http" | "https")
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "executor URL configuration is invalid" })),
        ));
    }
    endpoint
        .path_segments_mut()
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "executor URL cannot accept a path" })),
            )
        })?
        .extend(["elicit", "respond", resume_token]);
    Ok((endpoint, control_token))
}

/// What the claim transaction committed: the revalidated human, the run's
/// task, and the receipt that names this one dispatch.
struct ElicitationDispatchClaim {
    actor: String,
    governance: Value,
    task_id: Option<Uuid>,
    claim_receipt_id: Uuid,
}

/// One tenant transaction: the canonical authority lock, revalidation of the
/// same device-authorized human owner or admin, the run row lock, the one-shot
/// claim on the pending item, and its receipt. Executor I/O happens only after
/// this commits.
async fn claim_executor_elicitation_dispatch_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    action: &str,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<ElicitationDispatchClaim, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("elicitation claim", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    // The central guard checked the role before it released its connection.
    // Read it again under this lock so a demotion in between cannot decide.
    let authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| super::db_err("elicitation human authority", error))?
    .ok_or_else(super::tool_call_approvals::human_membership_required)?;
    if !super::agent_oversight::role_is_owner_or_admin(&authority.role) {
        return Err(elicitation_error(
            StatusCode::FORBIDDEN,
            "approval_owner_or_admin_required",
            "an owner or admin human membership is required for this decision",
        ));
    }
    let current: Option<(Option<Uuid>, sqlx::types::Json<Value>)> = sqlx::query_as(
        "SELECT task_id,meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("elicitation run lookup", error))?;
    let Some((task_id, meta)) = current else {
        return Err(elicitation_error(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "agent run not found",
        ));
    };
    let mut pending = pending_interaction_items(&meta.0);
    let Some(position) = pending
        .iter()
        .position(|item| is_pending_elicitation(item, resume_token))
    else {
        return Err(elicitation_error(
            StatusCode::CONFLICT,
            "run_interaction_not_pending",
            "elicitation is not pending for this company run",
        ));
    };
    if pending[position]
        .get("dispatch_state")
        .is_some_and(|state| !state.is_null())
    {
        return Err(elicitation_error(
            StatusCode::CONFLICT,
            "run_interaction_already_dispatched",
            "this elicitation response was already dispatched or needs reconciliation",
        ));
    }
    let claim_receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "run_elicitation_dispatch_claimed",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "company_os.run_elicitation_dispatch.v1",
            "run_id": run_id,
            "task_id": task_id,
            "elicitation_execution_id": resume_token,
            "action": action,
            "decider_membership_id": authority.membership_id,
            "decider_role": authority.role,
        }),
        &governance,
    )
    .await?;
    pending[position]["dispatch_state"] = json!(ELICITATION_DISPATCHING);
    pending[position]["dispatch_claim_receipt_id"] = json!(claim_receipt_id.to_string());
    pending[position]["dispatch_action"] = json!(action);
    sqlx::query("UPDATE agent_runs SET meta = meta || $3::jsonb WHERE id=$1 AND company_id=$2")
        .bind(run_id)
        .bind(company_id)
        .bind(sqlx::types::Json(
            json!({ "pending_interactions": pending }),
        ))
        .execute(&mut *tx)
        .await
        .map_err(|error| super::db_err("elicitation claim", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("elicitation claim commit", error))?;
    Ok(ElicitationDispatchClaim {
        actor,
        governance,
        task_id,
        claim_receipt_id,
    })
}

/// Why a committed claim could not be shown delivered.
struct ElicitationDeliveryFailure {
    reason: &'static str,
    executor_status: Option<u16>,
}

async fn deliver_executor_elicitation_response(
    endpoint: Url,
    control_token: String,
    payload: &Value,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<(), ElicitationDeliveryFailure> {
    let response = reqwest::Client::new()
        .post(endpoint)
        .bearer_auth(control_token)
        .json(payload)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(
                target: "hsm.execution_controller",
                company_id = %company_id,
                run_id = %run_id,
                error = %error,
                "executor elicitation response failed"
            );
            ElicitationDeliveryFailure {
                reason: "executor_unreachable",
                executor_status: None,
            }
        })?;
    if !response.status().is_success() {
        return Err(ElicitationDeliveryFailure {
            reason: "executor_rejected",
            executor_status: Some(response.status().as_u16()),
        });
    }
    Ok(())
}

/// Second transaction, after the executor accepted: remove the item, move the
/// run's human-wait state, and append the settlement receipt. It takes the run
/// row lock but not the authority lock and does not revalidate the decider:
/// the decision was authorized and receipted when the claim committed and the
/// executor has applied it, so a later revocation or safe mode must not be
/// able to strand an effect that already happened. The claim id fences it to
/// exactly the dispatch this request made.
async fn settle_executor_elicitation_delivery_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    action: &str,
    claim: &ElicitationDispatchClaim,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("elicitation settlement", error))?;
    let meta: Option<sqlx::types::Json<Value>> =
        sqlx::query_scalar("SELECT meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| super::db_err("elicitation settlement lookup", error))?;
    let meta = meta.map(|meta| meta.0).unwrap_or(Value::Null);
    let mut pending = pending_interaction_items(&meta);
    let Some(position) = pending.iter().position(|item| {
        is_pending_elicitation(item, resume_token)
            && item.get("dispatch_state").and_then(Value::as_str) == Some(ELICITATION_DISPATCHING)
            && elicitation_dispatch_claimed_by(item, claim.claim_receipt_id)
    }) else {
        return Err(elicitation_error(
            StatusCode::CONFLICT,
            "run_interaction_reconciliation_required",
            "the dispatched elicitation changed before settlement",
        ));
    };
    pending.remove(position);
    let loop_state = meta
        .get("loop_state")
        .and_then(Value::as_str)
        .unwrap_or("running");
    let next_loop = if pending.is_empty()
        && matches!(
            loop_state,
            "waiting_approval" | "waiting_elicitation" | "checkpointed"
        ) {
        "resuming"
    } else {
        loop_state
    }
    .to_string();
    let needs_human = !pending.is_empty();
    let summary = if action == "decline" {
        "Elicitation declined"
    } else {
        "Elicitation response delivered"
    };
    sqlx::query(
        "UPDATE agent_runs SET summary=$4, meta = meta || $3::jsonb WHERE id=$1 AND company_id=$2",
    )
    .bind(run_id)
    .bind(company_id)
    .bind(sqlx::types::Json(json!({
        "pending_interactions": pending,
        "needs_human": needs_human,
        "loop_state": next_loop,
        "pending_elicitation_checkpoint": Value::Null,
    })))
    .bind(summary)
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("elicitation settlement state", error))?;
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &claim.actor,
        "run_elicitation_response_delivered",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "company_os.run_elicitation_dispatch.v1",
            "run_id": run_id,
            "task_id": claim.task_id,
            "elicitation_execution_id": resume_token,
            "action": action,
            "claim_receipt_id": claim.claim_receipt_id,
            "loop_state": next_loop,
            "needs_human": needs_human,
        }),
        &claim.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("elicitation settlement commit", error))?;
    Ok(json!({
        "ok": true,
        "kind": "elicitation",
        "action": action,
        "run_id": run_id,
        "loop_state": next_loop,
        "needs_human": needs_human,
        "pending_interactions": pending,
        "claim_receipt_id": claim.claim_receipt_id,
        "receipt_event_id": receipt_id,
    }))
}

/// A claimed dispatch that cannot be shown delivered and settled: mark the item
/// `requires_reconciliation` (it stays pending, so the run still needs a human)
/// and append the receipt.
async fn mark_executor_elicitation_for_reconciliation_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    claim: &ElicitationDispatchClaim,
    reason: &str,
    executor_status: Option<u16>,
) -> Result<(), (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("elicitation reconciliation", error))?;
    let meta: Option<sqlx::types::Json<Value>> =
        sqlx::query_scalar("SELECT meta FROM agent_runs WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| super::db_err("elicitation reconciliation lookup", error))?;
    let mut pending = pending_interaction_items(&meta.map(|meta| meta.0).unwrap_or(Value::Null));
    let claimed = pending.iter().position(|item| {
        is_pending_elicitation(item, resume_token)
            && elicitation_dispatch_claimed_by(item, claim.claim_receipt_id)
    });
    if let Some(position) = claimed {
        pending[position]["dispatch_state"] = json!(ELICITATION_REQUIRES_RECONCILIATION);
        pending[position]["reconciliation_reason"] = json!(reason);
        sqlx::query("UPDATE agent_runs SET meta = meta || $3::jsonb WHERE id=$1 AND company_id=$2")
            .bind(run_id)
            .bind(company_id)
            .bind(sqlx::types::Json(
                json!({ "pending_interactions": pending, "needs_human": true }),
            ))
            .execute(&mut *tx)
            .await
            .map_err(|error| super::db_err("elicitation reconciliation state", error))?;
    }
    super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &claim.actor,
        "run_elicitation_requires_reconciliation",
        "agent_run",
        &run_id.to_string(),
        json!({
            "schema": "company_os.run_elicitation_dispatch.v1",
            "run_id": run_id,
            "task_id": claim.task_id,
            "elicitation_execution_id": resume_token,
            "claim_receipt_id": claim.claim_receipt_id,
            "reason": reason,
            "executor_status": executor_status,
            "item_marked": claimed.is_some(),
        }),
        &claim.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("elicitation reconciliation commit", error))
}

/// Best-effort wrapper: if the marker cannot be written either, the item keeps
/// its `dispatching` claim, which also refuses every replay.
async fn mark_executor_elicitation_for_reconciliation(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    resume_token: &str,
    claim: &ElicitationDispatchClaim,
    reason: &str,
    executor_status: Option<u16>,
) {
    if let Err((_, body)) = mark_executor_elicitation_for_reconciliation_tx(
        pool,
        company_id,
        run_id,
        resume_token,
        claim,
        reason,
        executor_status,
    )
    .await
    {
        tracing::error!(
            target: "hsm.execution_controller",
            company_id = %company_id,
            run_id = %run_id,
            claim_receipt_id = %claim.claim_receipt_id,
            error = %body.0,
            "elicitation reconciliation marker failed; the dispatching claim still refuses replay"
        );
    }
}

/// Ledger a 4xx refusal of this route as a reason-coded governance receipt,
/// then hand the refusal back unchanged. The receipt is evidence, not control
/// flow; 5xx results are server failures and are not refusals.
async fn record_elicitation_refusal(
    st: &ConsoleState,
    company_id: Uuid,
    actor: &str,
    run_id: Uuid,
    refusal: (StatusCode, Json<Value>),
) -> (StatusCode, Json<Value>) {
    if refusal.0.is_client_error() {
        super::http_worker::record_governance_refusal(
            st,
            company_id,
            actor,
            "run_elicitation_response_refused",
            "agent_run",
            run_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
    }
    refusal
}

/// A human owner or admin answers one pending executor elicitation, once.
///
/// Admission is the human-approval lane: a principal that only holds tasks
/// scope (an agent or a CLI session) is refused by the central guard. The
/// claim commits with its receipt before the executor is called; settlement
/// writes a second receipt. A claimed item is never dispatched again.
async fn post_executor_elicitation_response(
    State(st): State<ConsoleState>,
    Path((company_id, run_id, resume_token)): Path<(Uuid, Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<company_os_api::ExecutorElicitationResponseRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let action = match body.action {
        company_os_api::ExecutorElicitationAction::Accept => "accept",
        company_os_api::ExecutorElicitationAction::Decline => "decline",
    };
    let mut payload = json!({ "action": action });
    if let Some(text) = body.response_text.map(|value| value.trim().to_string()) {
        if !text.is_empty() {
            payload["content"] = json!({ "text": text });
        }
    }
    if resume_token.is_empty()
        || resume_token.len() > 128
        || resume_token.chars().any(char::is_control)
    {
        let refusal = elicitation_error(
            StatusCode::BAD_REQUEST,
            "run_interaction_invalid",
            "invalid resume token",
        );
        return Err(
            record_elicitation_refusal(&st, company_id, &admission.actor, run_id, refusal).await,
        );
    }
    if let Err(refusal) = admission.require_company(company_id) {
        return Err(
            record_elicitation_refusal(&st, company_id, &admission.actor, run_id, refusal).await,
        );
    }
    let (endpoint, control_token) = executor_elicitation_target(&resume_token)?;
    let claim = match claim_executor_elicitation_dispatch_tx(
        pool,
        company_id,
        run_id,
        &resume_token,
        action,
        &headers,
        &admission,
    )
    .await
    {
        Ok(claim) => claim,
        Err(refusal) => {
            return Err(record_elicitation_refusal(
                &st,
                company_id,
                &admission.actor,
                run_id,
                refusal,
            )
            .await);
        }
    };

    if let Err(failure) =
        deliver_executor_elicitation_response(endpoint, control_token, &payload, company_id, run_id)
            .await
    {
        mark_executor_elicitation_for_reconciliation(
            pool,
            company_id,
            run_id,
            &resume_token,
            &claim,
            failure.reason,
            failure.executor_status,
        )
        .await;
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "executor elicitation response could not be confirmed; it will not be replayed",
                "code": "run_interaction_reconciliation_required",
                "reason_code": failure.reason,
                "executor_status": failure.executor_status,
                "claim_receipt_id": claim.claim_receipt_id,
            })),
        ));
    }

    match settle_executor_elicitation_delivery_tx(
        pool,
        company_id,
        run_id,
        &resume_token,
        action,
        &claim,
    )
    .await
    {
        Ok(settled) => Ok(Json(settled)),
        Err((status, body)) => {
            tracing::error!(
                target: "hsm.execution_controller",
                company_id = %company_id,
                run_id = %run_id,
                status = %status,
                error = %body.0,
                "executor accepted the elicitation response but settlement failed"
            );
            mark_executor_elicitation_for_reconciliation(
                pool,
                company_id,
                run_id,
                &resume_token,
                &claim,
                "settlement_failed",
                None,
            )
            .await;
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": "the executor accepted the response but the run could not be settled; it will not be replayed",
                    "code": "run_interaction_reconciliation_required",
                    "reason_code": "settlement_failed",
                    "claim_receipt_id": claim.claim_receipt_id,
                })),
            ))
        }
    }
}

async fn get_execution_registry(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut backends = list_backends();
    if let Some(ref pool) = st.company_db {
        #[derive(sqlx::FromRow)]
        struct DaemonRow {
            device_id: String,
            agent_ref: String,
            execution_backend: Option<String>,
            execution_endpoint: Option<String>,
            status: String,
        }
        if let Ok(rows) = sqlx::query_as::<_, DaemonRow>(
            r#"SELECT device_id, agent_ref, execution_backend, execution_endpoint, status
               FROM runtime_daemons
               WHERE status IN ('online', 'idle')
               ORDER BY last_heartbeat_at DESC
               LIMIT 50"#,
        )
        .fetch_all(pool)
        .await
        {
            for d in rows {
                backends.push(ExecutionBackendInfo {
                    id: format!("daemon:{}:{}", d.device_id, d.agent_ref),
                    label: format!("Daemon {} ({})", d.agent_ref, d.device_id),
                    kind: d
                        .execution_backend
                        .unwrap_or_else(|| "remote_daemon".to_string()),
                    available: false,
                    endpoint: d.execution_endpoint,
                    notes: Some(format!(
                        "status={}; presence-only registration; remote execution retired",
                        d.status
                    )),
                });
            }
        }
    }
    Ok(Json(json!({ "backends": backends })))
}

async fn post_controlled_execute(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ControlledExecuteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut admission_tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("controlled execution admission failed: {error}") })),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut admission_tx,
        admission.company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (admitted_actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut admission_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let admitted_task: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(admission.company_id)
    .fetch_optional(&mut *admission_tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("controlled execution task lookup failed: {error}") })),
        )
    })?;
    if admitted_task.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut admission_tx,
        admission.company_id,
        &admitted_actor,
        "controlled_execution_requested",
        "task",
        &task_id.to_string(),
        json!({"requested_backend": body.backend.as_deref()}),
        &governance,
    )
    .await?;
    admission_tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("controlled execution admission failed: {error}") })),
        )
    })?;

    let backend = body
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            if raw.eq_ignore_ascii_case("default") {
                HSM_NATIVE_WORKER_ID.to_string()
            } else {
                canonical_execution_backend(raw)
                    .map(str::to_string)
                    .unwrap_or_else(|| raw.to_ascii_lowercase())
            }
        })
        .unwrap_or_else(|| HSM_NATIVE_WORKER_ID.to_string());

    match backend.as_str() {
        value if value == HSM_NATIVE_WORKER_ID => {
            // Delegate to existing execute-worker handler via internal JSON shape.
            let worker_body = super::ExecuteTaskWorkerBody {
                actor: body.actor,
                prompt: body.prompt,
                prepared_knowledge: None,
                trace_skill_candidate: None,
                skill_slug: body.skill_slug,
                ralph_iterations: body.ralph_iterations,
                risk_level: body.risk_level,
                backend: Some(HSM_NATIVE_WORKER_ID.to_string()),
                worker_lane: None,
                resume_if_stale: false,
                host_model_binding: None,
            };
            let out = super::http_worker::post_execute_task_worker_with_admission(
                &st,
                task_id,
                &headers,
                &admission,
                worker_body,
            )
            .await?;
            Ok(Json(json!({
                "backend": HSM_NATIVE_WORKER_ID,
                "controller": "company_os",
                "result": out.0,
            })))
        }
        "rlm_repl" | "rlm" | "repl" => {
            let worker_body = super::ExecuteTaskWorkerBody {
                actor: body.actor,
                prompt: body.prompt,
                prepared_knowledge: None,
                trace_skill_candidate: None,
                skill_slug: body.skill_slug,
                ralph_iterations: body.ralph_iterations,
                risk_level: body.risk_level,
                backend: Some("rlm_repl".to_string()),
                worker_lane: None,
                resume_if_stale: false,
                host_model_binding: None,
            };
            let out = super::http_worker::post_execute_task_worker_with_admission(
                &st,
                task_id,
                &headers,
                &admission,
                worker_body,
            )
            .await?;
            Ok(Json(json!({
                "backend": "rlm_repl",
                "controller": "company_os",
                "result": out.0,
            })))
        }
        "claude_harness" | "ax_harness" => Err((
            StatusCode::GONE,
            Json(json!({
                "error": LEGACY_HARNESS_REFUSAL,
                "backend": backend,
                "supported": [HSM_NATIVE_WORKER_ID, "rlm_repl"],
            })),
        )),
        "remote_daemon" => {
            let refusal = json!({
                "code": "remote_daemon_execution_retired",
                "error": "remote daemon execution is retired because it bypassed the governed worker runtime",
                "backend": "remote_daemon",
                "supported": [HSM_NATIVE_WORKER_ID, "rlm_repl"],
            });
            super::http_worker::record_dispatch_refusal(
                &st,
                admission.company_id,
                task_id,
                Some(admitted_actor),
                hsm_agent_runtime::RuntimeSurface::Console,
                StatusCode::GONE,
                &refusal,
                None,
            )
            .await;
            Err((StatusCode::GONE, Json(refusal)))
        }
        other => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("unknown backend: {other}"),
                "allowed": [HSM_NATIVE_WORKER_ID, "rlm_repl"],
            })),
        )),
    }
}

fn harness_execution_error_payload_code(
    error_code: &'static str,
    backend: &str,
    run_id: Uuid,
) -> Value {
    json!({ "error": error_code, "backend": backend, "run_id": run_id })
}

#[derive(sqlx::FromRow)]
struct ExpiredHarnessRun {
    id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    backend: String,
    owner_id: String,
}

fn expired_harness_run_error_payload(run: &ExpiredHarnessRun) -> Value {
    harness_execution_error_payload_code(
        HARNESS_OWNER_LEASE_EXPIRED_ERROR_CODE,
        &run.backend,
        run.id,
    )
}

async fn fail_expired_harness_run(
    pool: &sqlx::PgPool,
    run: &ExpiredHarnessRun,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // Reaping also appends an execution_error receipt after changing the run;
    // take the task row first so it cannot deadlock a task-first telemetry
    // writer that is waiting on this run row.
    execution_log::lock_dispatch_task_before_run_tx(&mut tx, run.task_id, run.company_id).await?;
    let updated = sqlx::query(
        r#"UPDATE agent_runs
           SET status='error', finished_at=now()
           WHERE id=$1 AND task_id=$2 AND company_id=$3 AND status='running'
             AND external_system=$4
             AND meta->>'harness_owner_id'=$5
             AND jsonb_typeof(meta->'harness_lease_expires_at_epoch_ms')='number'
             AND (meta->>'harness_lease_expires_at_epoch_ms')::numeric
                   <= extract(epoch FROM clock_timestamp()) * 1000"#,
    )
    .bind(run.id)
    .bind(run.task_id)
    .bind(run.company_id)
    .bind(&run.backend)
    .bind(&run.owner_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::RowNotFound);
    }
    execution_log::append_tx(
        &mut tx,
        run.task_id,
        run.company_id,
        "execution_error",
        "harness-run-reaper",
        expired_harness_run_error_payload(run),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn reconcile_expired_harness_runs(pool: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    let expired = sqlx::query_as::<_, ExpiredHarnessRun>(
        r#"SELECT id,task_id,company_id,external_system AS backend,
                  meta->>'harness_owner_id' AS owner_id
           FROM agent_runs
           WHERE status='running'
             AND task_id IS NOT NULL
             AND external_system IN ('claude_harness','ax_harness')
             AND jsonb_typeof(meta->'harness_owner_id')='string'
             AND jsonb_typeof(meta->'harness_lease_expires_at_epoch_ms')='number'
             AND (meta->>'harness_lease_expires_at_epoch_ms')::numeric
                   <= extract(epoch FROM clock_timestamp()) * 1000
           ORDER BY started_at ASC
           LIMIT 100"#,
    )
    .fetch_all(pool)
    .await?;

    let mut reconciled = 0_u64;
    for run in expired {
        if fail_expired_harness_run(pool, &run).await? {
            reconciled += 1;
        }
    }
    Ok(reconciled)
}

#[cfg(test)]
mod elicitation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    async fn seed_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Harness task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    async fn seed_run(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
               VALUES(
                   $1,$2,'claude_harness','running',
                   jsonb_build_object(
                       'harness_owner_id',$3::text,
                       'harness_lease_expires_at_epoch_ms',
                       (extract(epoch FROM clock_timestamp()) * 1000)::bigint + $4::bigint,
                       'task_lifecycle_authority','none',
                       'result_classification','observational_nonterminal'
                   )
               )
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(Uuid::new_v4())
        .bind(30_000_i64)
        .fetch_one(pool)
        .await
        .expect("seed running harness run")
    }

    #[test]
    fn supported_registry_excludes_ungoverned_execution_lifecycles() {
        let backends = list_backends();
        assert!(backends
            .iter()
            .any(|backend| backend.id == HSM_NATIVE_WORKER_ID && backend.available));
        assert!(backends
            .iter()
            .any(|backend| backend.id == "rlm_repl" && backend.available));
        assert!(backends
            .iter()
            .any(|backend| backend.id == "remote_daemon" && !backend.available));
        assert!(!backends
            .iter()
            .any(|backend| backend.id == "claude_harness"));
        assert!(!backends.iter().any(|backend| backend.id == "ax_harness"));
    }

    /// Seed a governed principal (agent + token + SCOPE_TASKS delegation) so
    /// the controlled-execute admission revalidation is reachable in tests.
    async fn governed_task_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed delegation root");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("seed governed agent");
        let token = format!("hsmp_exec_{}_{}", name, Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::hash_principal_token(&token))
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("seed task delegation");
        let mut headers = HeaderMap::new();
        headers.insert(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        headers
    }

    /// Public-seam contract for the retired remote-daemon lane: dispatching
    /// through the controlled-execute route must answer HTTP 410 AND leave a
    /// durable reason-coded `dispatch_refused` receipt — not just hide the
    /// backend from the registry.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn retired_remote_daemon_dispatch_returns_gone_with_a_durable_refusal_receipt(
        pool: PgPool,
    ) {
        let (company_id, task_id) = seed_task(&pool, "remote-daemon-retired").await;
        let headers = governed_task_headers(&pool, company_id, "operator").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-remote-daemon-retired"),
            Some(pool.clone()),
        );

        let (status, body) = post_controlled_execute(
            State(state),
            axum::extract::Path(task_id),
            headers,
            axum::Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "operator".into(),
                platform_authority: false,
            }),
            Json(ControlledExecuteBody {
                backend: Some("remote_daemon".into()),
                actor: None,
                prompt: None,
                skill_slug: None,
                ralph_iterations: None,
                risk_level: None,
            }),
        )
        .await
        .expect_err("retired remote-daemon dispatch must refuse");
        assert_eq!(status, StatusCode::GONE, "refusal body: {}", body.0);
        assert_eq!(body.0["code"], "remote_daemon_execution_retired");

        let (event_type, actor, payload): (String, String, Value) = sqlx::query_as(
            r#"SELECT event_type,actor,payload FROM task_events
                WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("retired dispatch must leave a durable refusal receipt");
        assert_eq!(event_type, "dispatch_refused");
        assert_eq!(actor, "company-os-admission");
        assert_eq!(payload["reason"], "remote_daemon_execution_retired");
        assert_eq!(payload["http_status"], 410);
    }

    async fn set_harness_lease(
        pool: &PgPool,
        run_id: Uuid,
        owner_id: Uuid,
        expires_at_epoch_ms: i64,
    ) {
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = meta || jsonb_build_object(
                   'harness_owner_id', $2::text,
                   'harness_lease_expires_at_epoch_ms', $3::bigint
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .bind(owner_id)
        .bind(expires_at_epoch_ms)
        .execute(pool)
        .await
        .expect("set harness lease fixture");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_expired_orphan_is_reconciled_with_error_receipt(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-expired-orphan").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        set_harness_lease(
            &pool,
            run_id,
            Uuid::new_v4(),
            chrono::Utc::now().timestamp_millis() - 60_000,
        )
        .await;

        let reconciled = reconcile_expired_harness_runs(&pool)
            .await
            .expect("reconcile expired harness runs");
        assert_eq!(reconciled, 1);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "error");
        let payload: sqlx::types::Json<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='execution_error'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("expired orphan must have an error receipt");
        assert_eq!(payload.0["run_id"], json!(run_id));
        assert_eq!(payload.0["error"], HARNESS_OWNER_LEASE_EXPIRED_ERROR_CODE);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn harness_active_future_lease_is_not_reaped(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "harness-active-lease").await;
        let run_id = seed_run(&pool, company_id, task_id).await;
        set_harness_lease(
            &pool,
            run_id,
            Uuid::new_v4(),
            chrono::Utc::now().timestamp_millis() + 60_000,
        )
        .await;

        let reconciled = reconcile_expired_harness_runs(&pool)
            .await
            .expect("scan active harness runs");
        assert_eq!(reconciled, 0);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "running");
    }
}
