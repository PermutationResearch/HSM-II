//! Company-scoped human approval for governed registry tool calls.
//!
//! When the composed tool policy asks for a human, a Company run records a
//! pending `company_approval_requests` row keyed to the call's exact approval
//! identity (the `approval:v1:` digest over tool, parameters, execution scope
//! and descriptor) and returns immediately. A human other than the requesting
//! run decides it through
//! `POST /api/company/companies/:company_id/tool-call-approvals/decision`. An
//! approval mints a single-use, expiring grant that only the identical call can
//! consume; a rejection refuses that call until the request lapses.
//!
//! This replaces the process-global `approvals.json` store for Company runs:
//! that file was shared by every tenant, rewritten without a lock, polled every
//! 1.5 s inside the tool call, and its decision route was never mounted by
//! `hsm_console`, so a Company tool call that needed approval could only time
//! out.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

const REQUEST_SCHEMA: &str = "hsm.company_os.tool_call_approval_request.v1";
const DECISION_SCHEMA: &str = "hsm.company_os.tool_call_approval_decision.v1";
const PENDING_TTL_SECONDS: i64 = 86_400;
const GRANT_TTL_SECONDS: i64 = 900;
const SUMMARY_MAX_CHARS: usize = 2_048;

/// Outcome of asking the Company ledger whether a tool call may run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolCallApproval {
    /// A separate human approved this exact call. Inspection leaves the grant
    /// approved; transactional admission or a generic claim consumes it.
    Allowed {
        approval_request_id: Uuid,
        decided_by: String,
    },
    /// A human rejected this exact call.
    Rejected {
        approval_request_id: Uuid,
        decided_by: String,
    },
    /// No decision yet; the pending request is recorded.
    Pending { approval_request_id: Uuid },
}

/// The principal a tool-call approval request is recorded against. The run,
/// not the operator who started it, requests the call, so the run can never
/// approve itself while its operator can.
pub fn run_requester(run_id: Uuid) -> String {
    format!("run:{run_id}")
}

async fn lock_subject(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    approval_key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("tool_call_approval:{company_id}:{approval_key}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn expire_lapsed(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    approval_key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status='expired', updated_at=clock_timestamp()
           WHERE company_id=$1 AND action_type='tool_call' AND subject_id=$2
             AND status IN ('pending','approved')
             AND expires_at IS NOT NULL AND expires_at<=clock_timestamp()"#,
    )
    .bind(company_id)
    .bind(approval_key)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn bounded(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Decide whether the exact call `approval_key` may run now, recording a
/// pending request when no human has decided it yet. Never waits.
pub async fn admit_tool_call(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    approval_key: &str,
    tool_name: &str,
    summary: &str,
) -> Result<ToolCallApproval, sqlx::Error> {
    let requester = run_requester(run_id);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let outcome = admit_approval_tx(
        &mut tx,
        company_id,
        &requester,
        Some(run_id),
        task_id,
        approval_key,
        tool_name,
        summary,
    )
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

/// Inspect a Company tool grant without consuming it. The generic Tool trait
/// can still be refused by later authority, checkpoint, or budget checks.
/// The registry claims the exact returned request immediately before dispatch.
pub async fn inspect_tool_call(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    approval_key: &str,
    tool_name: &str,
    summary: &str,
) -> Result<ToolCallApproval, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let outcome = approval_state_tx(
        &mut tx,
        company_id,
        &run_requester(run_id),
        Some(run_id),
        task_id,
        approval_key,
        tool_name,
        summary,
        false,
    )
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

/// Transaction core of [`admit_tool_call`] for callers that must consume the
/// grant atomically with the effect it authorizes (the effect's rows are
/// written in the same transaction). `requester` is the principal asking; a
/// grant decided by that same principal is never consumed. The caller commits.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn admit_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    requester: &str,
    run_id: Option<Uuid>,
    task_id: Option<Uuid>,
    approval_key: &str,
    tool_name: &str,
    summary: &str,
) -> Result<ToolCallApproval, sqlx::Error> {
    approval_state_tx(
        tx,
        company_id,
        requester,
        run_id,
        task_id,
        approval_key,
        tool_name,
        summary,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn approval_state_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    requester: &str,
    run_id: Option<Uuid>,
    task_id: Option<Uuid>,
    approval_key: &str,
    tool_name: &str,
    summary: &str,
    consume_grant: bool,
) -> Result<ToolCallApproval, sqlx::Error> {
    lock_subject(tx, company_id, approval_key).await?;
    expire_lapsed(tx, company_id, approval_key).await?;

    let grant = sqlx::query(
        r#"SELECT id, decided_by FROM company_approval_requests
           WHERE company_id=$1 AND action_type='tool_call' AND subject_id=$2
             AND status='approved' AND decided_by IS NOT NULL
             AND decided_by<>$3
           ORDER BY decided_at DESC
           LIMIT 1
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(approval_key)
    .bind(requester)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(grant) = grant {
        let approval_request_id: Uuid = grant.get("id");
        let decided_by: String = grant.get("decided_by");
        if !consume_grant {
            return Ok(ToolCallApproval::Allowed {
                approval_request_id,
                decided_by,
            });
        }
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events
                 (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, $2, 'tool_call_approval_consumed', 'tool_call_approval', $3, $4, 'info')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(requester)
        .bind(approval_request_id.to_string())
        .bind(SqlxJson(json!({
            "schema": DECISION_SCHEMA,
            "approval_request_id": approval_request_id,
            "approval_key": approval_key,
            "tool_name": tool_name,
            "run_id": run_id,
            "task_id": task_id,
            "decided_by": decided_by,
            "one_shot": true,
        })))
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET status='consumed', consumed_at=clock_timestamp(),
                   consumed_receipt_id=$3, updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2"#,
        )
        .bind(company_id)
        .bind(approval_request_id)
        .bind(receipt_id)
        .execute(&mut **tx)
        .await?;
        return Ok(ToolCallApproval::Allowed {
            approval_request_id,
            decided_by,
        });
    }

    let rejection = sqlx::query(
        r#"SELECT id, decided_by FROM company_approval_requests
           WHERE company_id=$1 AND action_type='tool_call' AND subject_id=$2
             AND status='rejected'
             AND decided_at > clock_timestamp() - ($3::bigint * interval '1 second')
           ORDER BY decided_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(approval_key)
    .bind(PENDING_TTL_SECONDS)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(rejection) = rejection {
        return Ok(ToolCallApproval::Rejected {
            approval_request_id: rejection.get("id"),
            decided_by: rejection
                .get::<Option<String>, _>("decided_by")
                .unwrap_or_default(),
        });
    }

    let pending: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_approval_requests
           WHERE company_id=$1 AND action_type='tool_call' AND subject_id=$2
             AND status='pending'
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(approval_key)
    .fetch_optional(&mut **tx)
    .await?;
    let approval_request_id = match pending {
        Some(id) => id,
        None => {
            sqlx::query_scalar(
                r#"INSERT INTO company_approval_requests
                     (company_id, risk_domain, risk_level, action_type, subject_type, subject_id,
                      request_payload, policy_reason, status, requested_by, expires_at)
                   VALUES ($1, 'agent_tool_calls', 'high', 'tool_call', 'tool_call', $2,
                           $3, 'tool policy requires human approval', 'pending', $4,
                           clock_timestamp() + ($5::bigint * interval '1 second'))
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(approval_key)
            .bind(SqlxJson(json!({
                "schema": REQUEST_SCHEMA,
                "approval_key": approval_key,
                "tool_name": tool_name,
                "summary": bounded(summary, SUMMARY_MAX_CHARS),
                "run_id": run_id,
                "task_id": task_id,
            })))
            .bind(requester)
            .bind(PENDING_TTL_SECONDS)
            .fetch_one(&mut **tx)
            .await?
        }
    };
    Ok(ToolCallApproval::Pending {
        approval_request_id,
    })
}

/// Claim an inspected grant and record the one allowed generic execution
/// attempt in the same tenant transaction. A repeated or raced claim fails;
/// neither a process crash nor an async error can put the grant back.
#[allow(clippy::too_many_arguments)]
pub async fn claim_tool_call(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    approval_request_id: Uuid,
    approval_key: &str,
    tool_name: &str,
    call_id: &str,
    idempotency_digest: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    let requester = run_requester(run_id);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let grant = admit_approval_tx(
        &mut tx,
        company_id,
        &requester,
        Some(run_id),
        task_id,
        approval_key,
        tool_name,
        "claim inspected tool call",
    )
    .await?;
    if !matches!(grant, ToolCallApproval::Allowed { approval_request_id: id, .. } if id == approval_request_id)
    {
        return Err(sqlx::Error::Protocol(
            "the inspected tool-call approval is no longer claimable".into(),
        ));
    }
    let row = sqlx::query(
        r#"SELECT requested_by, request_payload, consumed_receipt_id
           FROM company_approval_requests WHERE company_id=$1 AND id=$2
           AND action_type='tool_call' AND subject_id=$3 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(approval_request_id)
    .bind(approval_key)
    .fetch_one(&mut *tx)
    .await?;
    let payload: SqlxJson<Value> = row.get("request_payload");
    if row.get::<Option<String>, _>("requested_by").as_deref() != Some(requester.as_str())
        || payload.0.get("run_id") != Some(&json!(run_id))
        || payload.0.get("task_id") != Some(&json!(task_id))
        || payload.0.get("tool_name") != Some(&json!(tool_name))
    {
        return Err(sqlx::Error::Protocol(
            "tool-call approval identity changed before claim".into(),
        ));
    }
    let receipt_id: Uuid = row.try_get("consumed_receipt_id")?;
    let attempt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_tool_call_approval_attempts
           (company_id,approval_request_id,run_id,task_id,call_id,approval_key,
            tool_name,idempotency_digest,claim_receipt_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id"#,
    )
    .bind(company_id)
    .bind(approval_request_id)
    .bind(run_id)
    .bind(task_id)
    .bind(call_id)
    .bind(approval_key)
    .bind(tool_name)
    .bind(idempotency_digest)
    .bind(receipt_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(attempt_id)
}

/// Settle a claimed generic attempt. A failed mutating call must use
/// `requires_reconciliation` because Tool::execute can have opaque effects.
/// Retrying the same terminal settlement is idempotent; no grant is restored.
pub async fn settle_tool_call(
    pool: &PgPool,
    company_id: Uuid,
    attempt_id: Uuid,
    status: &str,
) -> Result<(), sqlx::Error> {
    if !matches!(
        status,
        "succeeded" | "failed_read_only" | "requires_reconciliation"
    ) {
        return Err(sqlx::Error::Protocol(
            "invalid tool-call attempt settlement".into(),
        ));
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let row = sqlx::query(
        r#"SELECT approval_request_id, run_id, call_id, approval_key, status
           FROM company_tool_call_approval_attempts
           WHERE company_id=$1 AND id=$2 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await?;
    let current: String = row.get("status");
    if current == status {
        return Ok(());
    }
    if current != "claimed" {
        return Err(sqlx::Error::Protocol(
            "tool-call attempt already settled with a different outcome".into(),
        ));
    }
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity)
           VALUES ($1,$2,'tool_call_approval_attempt_settled',
                   'tool_call_approval_attempt',$3,$4,'info') RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_requester(row.get("run_id")))
    .bind(attempt_id.to_string())
    .bind(SqlxJson(json!({
        "schema": "hsm.company_os.tool_call_approval_attempt.v1",
        "attempt_id": attempt_id,
        "approval_request_id": row.get::<Uuid, _>("approval_request_id"),
        "approval_key": row.get::<String, _>("approval_key"),
        "call_id": row.get::<String, _>("call_id"),
        "status": status,
    })))
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        r#"UPDATE company_tool_call_approval_attempts
           SET status=$3,settled_at=clock_timestamp(),settlement_receipt_id=$4
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(attempt_id)
    .bind(status)
    .bind(receipt_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "error": code, "message": message.into() })),
    )
}

fn db_error(code: &'static str) -> impl Fn(sqlx::Error) -> (StatusCode, Json<Value>) {
    move |error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            code,
            error_value.to_string(),
        )
    }
}

/// Transaction core of a human decision on a pending tool-call approval.
/// Enforces a live pending request, expiry, and that the requesting run is not
/// the decider, then records the decision and its receipt.
pub(crate) async fn decide_tool_call_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    approval_key: &str,
    actor: &str,
    decision: &str,
    reason: Option<&str>,
    governance: &Value,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let (status_value, event_action, grant_ttl) = match decision {
        "approve" => (
            "approved",
            "tool_call_approval_granted",
            Some(GRANT_TTL_SECONDS),
        ),
        "reject" => ("rejected", "tool_call_approval_rejected", None),
        _ => {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "tool_call_approval_decision_invalid",
                "decision must be approve or reject",
            ))
        }
    };
    lock_subject(tx, company_id, approval_key)
        .await
        .map_err(db_error("tool_call_approval_lock_failed"))?;
    let row = sqlx::query(
        r#"SELECT id, requested_by, request_payload,
                  (expires_at IS NOT NULL AND expires_at<=clock_timestamp()) AS lapsed
           FROM company_approval_requests
           WHERE company_id=$1 AND action_type='tool_call' AND subject_id=$2
             AND status='pending'
           ORDER BY created_at DESC
           LIMIT 1
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(approval_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("tool_call_approval_lookup_failed"))?;
    let Some(row) = row else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "tool_call_approval_not_pending",
            "no pending approval for this tool call",
        ));
    };
    let approval_request_id: Uuid = row.get("id");
    if row.get::<bool, _>("lapsed") {
        expire_lapsed(tx, company_id, approval_key)
            .await
            .map_err(db_error("tool_call_approval_expire_failed"))?;
        return Err(error(
            StatusCode::CONFLICT,
            "tool_call_approval_expired",
            "approval request expired before a decision",
        ));
    }
    let requested_by: Option<String> = row.get("requested_by");
    if requested_by
        .as_deref()
        .is_some_and(|requester| requester.trim().eq_ignore_ascii_case(actor.trim()))
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "tool_call_approval_separation_required",
            "the requesting run cannot decide its own tool call",
        ));
    }
    let request_payload: SqlxJson<Value> = row.get("request_payload");
    super::agent_oversight::require_declared_approval_authority_tx(
        tx,
        company_id,
        actor,
        &request_payload.0,
    )
    .await?;
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status=$3, decided_by=$4, decided_at=clock_timestamp(),
               expires_at=CASE WHEN $5::bigint IS NULL THEN expires_at
                               ELSE clock_timestamp() + ($5::bigint * interval '1 second') END,
               updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(approval_request_id)
    .bind(status_value)
    .bind(actor)
    .bind(grant_ttl)
    .execute(&mut **tx)
    .await
    .map_err(db_error("tool_call_approval_decide_failed"))?;
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        event_action,
        "tool_call_approval",
        &approval_request_id.to_string(),
        json!({
            "schema": DECISION_SCHEMA,
            "approval_request_id": approval_request_id,
            "approval_key": approval_key,
            "decision": status_value,
            "decided_by": actor,
            "requested_by": requested_by,
            "reason": reason,
            "one_shot": true,
            "grant_ttl_seconds": grant_ttl,
        }),
        governance,
    )
    .await?;
    Ok(json!({
        "schema": DECISION_SCHEMA,
        "approval_request_id": approval_request_id,
        "approval_key": approval_key,
        "status": status_value,
        "decided_by": actor,
        "receipt_event_id": receipt_id,
        "one_shot": true,
        "grant_expires_in_seconds": grant_ttl,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionBody {
    approval_key: String,
    decision: String,
    #[serde(default)]
    reason: Option<String>,
}

async fn decide_tool_call_approval(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let approval_key = body.approval_key.trim();
    if !approval_key.starts_with("approval:v1:") || approval_key.len() > 128 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "tool_call_approval_key_invalid",
            "approval_key must be an approval:v1: identity",
        ));
    }
    if body
        .reason
        .as_deref()
        .is_some_and(|reason| reason.len() > 1_024 || reason.chars().any(char::is_control))
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "tool_call_approval_reason_invalid",
            "reason must contain at most 1024 safe characters",
        ));
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error("tool_call_approval_transaction_failed"))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let receipt = match decide_tool_call_approval_tx(
        &mut tx,
        company_id,
        approval_key,
        &actor,
        body.decision.trim(),
        body.reason.as_deref(),
        &governance,
    )
    .await
    {
        Ok(receipt) => receipt,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                drop(tx);
                super::http_worker::record_governance_refusal(
                    &state,
                    company_id,
                    &actor,
                    "tool_call_approval_decision_refused",
                    "tool_call_approval",
                    approval_key.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    tx.commit()
        .await
        .map_err(db_error("tool_call_approval_commit_failed"))?;
    Ok(Json(receipt))
}

/// Operator decisions on pending tool-call approvals. The route takes the
/// canonical authority lock and revalidates admission in its own transaction.
pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/tool-call-approvals/decision",
        post(decide_tool_call_approval),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str =
        "approval:v1:0000000000000000000000000000000000000000000000000000000000000001";

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    async fn decide(
        pool: &PgPool,
        company_id: Uuid,
        actor: &str,
        decision: &str,
    ) -> Result<Value, StatusCode> {
        let mut tx = pool.begin().await.expect("begin");
        let result = decide_tool_call_approval_tx(
            &mut tx,
            company_id,
            KEY,
            actor,
            decision,
            None,
            &json!({}),
        )
        .await
        .map_err(|(status, _)| status);
        if result.is_ok() {
            tx.commit().await.expect("commit");
        }
        result
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_approved_call_runs_exactly_once(pool: PgPool) {
        let company_id = seed_company(&pool, "tool-approval-once").await;
        let run_id = Uuid::new_v4();
        let first = admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit");
        assert!(
            matches!(first, ToolCallApproval::Pending { .. }),
            "{first:?}"
        );
        let repeat = admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit again");
        assert_eq!(first, repeat, "an undecided call keeps one pending request");

        decide(&pool, company_id, "operator:alice", "approve")
            .await
            .expect("approve");

        let allowed = admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit approved");
        assert!(
            matches!(allowed, ToolCallApproval::Allowed { .. }),
            "{allowed:?}"
        );
        let again = admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit after consume");
        assert!(
            matches!(again, ToolCallApproval::Pending { .. }),
            "the grant is single-use: {again:?}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn generic_approval_is_not_consumed_until_the_exact_attempt_is_claimed(pool: PgPool) {
        let company_id = seed_company(&pool, "tool-approval-attempt").await;
        let run_id = Uuid::new_v4();
        let task_id = Some(Uuid::new_v4());
        let first = inspect_tool_call(&pool, company_id, run_id, task_id, KEY, "bash", "tool=bash")
            .await
            .expect("request approval");
        assert!(matches!(first, ToolCallApproval::Pending { .. }));
        decide(&pool, company_id, "operator:alice", "approve")
            .await
            .expect("approve");

        let approved =
            inspect_tool_call(&pool, company_id, run_id, task_id, KEY, "bash", "tool=bash")
                .await
                .expect("inspect before later guards");
        let ToolCallApproval::Allowed {
            approval_request_id,
            ..
        } = approved
        else {
            panic!("approval must be visible without consumption: {approved:?}");
        };
        let still_approved: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(approval_request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            still_approved, "approved",
            "a pre-effect refusal keeps the grant"
        );
        assert!(matches!(
            inspect_tool_call(&pool, company_id, run_id, task_id, KEY, "bash", "tool=bash")
                .await
                .unwrap(),
            ToolCallApproval::Allowed { .. }
        ));

        let wrong_run = claim_tool_call(
            &pool,
            company_id,
            Uuid::new_v4(),
            task_id,
            approval_request_id,
            KEY,
            "bash",
            "call-1",
            None,
        )
        .await;
        assert!(wrong_run.is_err(), "a different run cannot claim the grant");
        let attempt_id = claim_tool_call(
            &pool,
            company_id,
            run_id,
            task_id,
            approval_request_id,
            KEY,
            "bash",
            "call-1",
            None,
        )
        .await
        .expect("claim after all pre-effect checks");
        assert!(
            claim_tool_call(
                &pool,
                company_id,
                run_id,
                task_id,
                approval_request_id,
                KEY,
                "bash",
                "call-1",
                None
            )
            .await
            .is_err(),
            "a concurrent or repeated dispatch cannot claim one grant twice"
        );
        let claim_state: (String, String) = sqlx::query_as(
            "SELECT a.status,r.status FROM company_tool_call_approval_attempts a \
             JOIN company_approval_requests r ON r.id=a.approval_request_id \
             WHERE a.company_id=$1 AND a.id=$2",
        )
        .bind(company_id)
        .bind(attempt_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(claim_state, ("claimed".into(), "consumed".into()));
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM governance_events WHERE company_id=$1 \
                 AND action='tool_call_approval_consumed' AND subject_id=$2",
            )
            .bind(company_id)
            .bind(approval_request_id.to_string())
            .fetch_one(&pool)
            .await
            .unwrap(),
            1,
            "the claim and consumption receipt commit together"
        );

        // A crash or ambiguous timeout leaves this row claimed. A later
        // retry must reconcile instead of silently restoring the grant.
        let unfinished: String = sqlx::query_scalar(
            "SELECT status FROM company_tool_call_approval_attempts WHERE id=$1",
        )
        .bind(attempt_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unfinished, "claimed");
        settle_tool_call(&pool, company_id, attempt_id, "requires_reconciliation")
            .await
            .expect("record opaque failure");
        settle_tool_call(&pool, company_id, attempt_id, "requires_reconciliation")
            .await
            .expect("same settlement is idempotent");
        assert!(
            settle_tool_call(&pool, company_id, attempt_id, "succeeded")
                .await
                .is_err(),
            "terminal settlement cannot be rewritten"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_rejected_call_is_refused(pool: PgPool) {
        let company_id = seed_company(&pool, "tool-approval-reject").await;
        let run_id = Uuid::new_v4();
        admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit");
        decide(&pool, company_id, "operator:alice", "reject")
            .await
            .expect("reject");
        let refused = admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit rejected");
        assert!(
            matches!(refused, ToolCallApproval::Rejected { .. }),
            "{refused:?}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_owner_reserved_approval_refuses_an_admin_decider(pool: PgPool) {
        let company_id = seed_company(&pool, "tool-approval-owner-reserved").await;
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active'),($1,'ops','admin','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed owner and admin");
        let run_id = Uuid::new_v4();
        admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit");
        sqlx::query(
            "UPDATE company_approval_requests SET request_payload=request_payload||'{\"required_authority\":\"owner\"}' WHERE company_id=$1 AND subject_id=$2",
        )
        .bind(company_id)
        .bind(KEY)
        .execute(&pool)
        .await
        .expect("reserve the decision");

        let ops_id: Uuid =
            sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='ops'")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("load admin");
        let ops_token = "hsmp_owner_reserved_approval_admin";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'ops',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            ops_token,
        ))
        .bind(ops_id)
        .execute(&pool)
        .await
        .expect("seed admin token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            ops_token.parse().unwrap(),
        );
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let (status, _) = decide_tool_call_approval(
            State(state),
            Path(company_id),
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "ops".into(),
                platform_authority: false,
            }),
            Json(DecisionBody {
                approval_key: KEY.into(),
                decision: "approve".into(),
                reason: None,
            }),
        )
        .await
        .expect_err("an admin cannot decide an owner-reserved approval");
        assert_eq!(status, StatusCode::FORBIDDEN);
        let receipt: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events WHERE company_id=$1 AND action='tool_call_approval_decision_refused' AND subject_id=$2",
        )
        .bind(company_id)
        .bind(KEY)
        .fetch_one(&pool)
        .await
        .expect("refusal receipt");
        assert_eq!(
            receipt,
            super::super::agent_oversight::REASON_OWNER_REQUIRED
        );
        let pending: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND subject_id=$2",
        )
        .bind(company_id)
        .bind(KEY)
        .fetch_one(&pool)
        .await
        .expect("load approval");
        assert_eq!(pending, "pending");

        decide(&pool, company_id, "owner", "approve")
            .await
            .expect("the owner decides it");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn the_requesting_run_cannot_approve_itself(pool: PgPool) {
        let company_id = seed_company(&pool, "tool-approval-separation").await;
        let run_id = Uuid::new_v4();
        admit_tool_call(&pool, company_id, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit");
        let status = decide(&pool, company_id, &run_requester(run_id), "approve")
            .await
            .expect_err("self-approval refused");
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn approvals_do_not_cross_companies(pool: PgPool) {
        let first = seed_company(&pool, "tool-approval-tenant-a").await;
        let second = seed_company(&pool, "tool-approval-tenant-b").await;
        let run_id = Uuid::new_v4();
        admit_tool_call(&pool, first, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit first");
        decide(&pool, first, "operator:alice", "approve")
            .await
            .expect("approve first");
        let other = admit_tool_call(&pool, second, run_id, None, KEY, "bash", "tool=bash")
            .await
            .expect("admit second");
        assert!(
            matches!(other, ToolCallApproval::Pending { .. }),
            "another company's approval must not allow this call: {other:?}"
        );
    }
}
