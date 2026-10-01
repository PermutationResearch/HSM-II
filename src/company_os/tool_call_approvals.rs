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
    /// A separate human approved this exact call; the grant is now consumed.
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
    // Separation by name alone let one agent approve another agent's send.
    // A decision is a human act: model-driven principals are refused whatever
    // scope they hold.
    if super::agent_oversight::principal_is_model_driven_tx(tx, company_id, actor)
        .await
        .map_err(db_error("tool_call_approval_decider_lookup_failed"))?
    {
        return Err(super::agent_oversight::decider_not_human());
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalEffectApprovalBody {
    approval_key: String,
    tool_name: String,
    summary: String,
    #[serde(default)]
    requester_ref: Option<String>,
}

const EXTERNAL_TOOL_NAME_MAX_CHARS: usize = 128;
const EXTERNAL_SUMMARY_MAX_CHARS: usize = 2_000;
const EXTERNAL_REQUESTER_REF_MAX_CHARS: usize = 128;

fn valid_external_approval_key(key: &str) -> bool {
    key.strip_prefix("approval:v1:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    })
}

fn bounded_field(
    value: &str,
    max_chars: usize,
    code: &'static str,
) -> Result<String, (StatusCode, Json<Value>)> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max_chars || value.chars().any(char::is_control)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            code,
            format!("must be 1..={max_chars} characters without control characters"),
        ));
    }
    Ok(value.to_string())
}

/// `POST …/external-effect-approvals` — a service outside the Rust core (the
/// MailOps CRM, call, and connector executors) asks for permission to run one
/// exact effect. A human-approved grant for that `approval_key` is consumed
/// now (200), or a pending request is recorded for a person to decide on the
/// tool-call decision route (428), or a recent rejection refuses it (403).
/// The decision itself never happens here, and agents cannot decide.
async fn request_external_effect_approval(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ExternalEffectApprovalBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let approval_key = body.approval_key.trim();
    if !valid_external_approval_key(approval_key) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "external_approval_key_invalid",
            "approval_key must be approval:v1: followed by 64 lowercase hex characters",
        ));
    }
    let tool_name = bounded_field(
        &body.tool_name,
        EXTERNAL_TOOL_NAME_MAX_CHARS,
        "external_approval_tool_name_invalid",
    )?;
    // The summary is prose a person reads before deciding; line breaks and
    // tabs are folded to spaces rather than refused.
    let folded: String = body
        .summary
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut summary = bounded_field(
        &folded,
        EXTERNAL_SUMMARY_MAX_CHARS,
        "external_approval_summary_invalid",
    )?;
    if let Some(reference) = body.requester_ref.as_deref() {
        let reference = bounded_field(
            reference,
            EXTERNAL_REQUESTER_REF_MAX_CHARS,
            "external_approval_requester_ref_invalid",
        )?;
        summary = format!("{summary} (request {reference})");
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error("external_approval_transaction_failed"))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let outcome = admit_approval_tx(
        &mut tx,
        company_id,
        &actor,
        None,
        None,
        approval_key,
        &tool_name,
        &summary,
    )
    .await
    .map_err(db_error("external_approval_admission_failed"))?;
    // Commit every outcome: a consumed grant must stay consumed, and a pending
    // request must stay visible to the people who decide it.
    tx.commit()
        .await
        .map_err(db_error("external_approval_commit_failed"))?;
    Ok(match outcome {
        ToolCallApproval::Allowed {
            approval_request_id,
            decided_by,
        } => (
            StatusCode::OK,
            Json(json!({
                "status": "allowed",
                "approval_request_id": approval_request_id,
                "approval_key": approval_key,
                "decided_by": decided_by,
                "one_shot": true,
            })),
        ),
        ToolCallApproval::Pending {
            approval_request_id,
        } => (
            StatusCode::PRECONDITION_REQUIRED,
            Json(json!({
                "status": "approval_required",
                "approval_request_id": approval_request_id,
                "approval_key": approval_key,
                "decision_route": format!(
                    "/api/company/companies/{company_id}/tool-call-approvals/decision"
                ),
            })),
        ),
        ToolCallApproval::Rejected {
            approval_request_id,
            decided_by,
        } => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "status": "approval_rejected",
                "approval_request_id": approval_request_id,
                "approval_key": approval_key,
                "decided_by": decided_by,
            })),
        ),
    })
}

/// Operator decisions on pending tool-call approvals. The route takes the
/// canonical authority lock and revalidates admission in its own transaction.
/// External services request approvals for their own effects on the sibling
/// route; only people decide them.
pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tool-call-approvals/decision",
            post(decide_tool_call_approval),
        )
        .route(
            "/api/company/companies/:company_id/external-effect-approvals",
            post(request_external_effect_approval),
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
    async fn an_external_service_runs_only_on_a_consumed_human_grant(pool: PgPool) {
        let company_id = seed_company(&pool, "external-effect-approval").await;
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed owner");
        let service_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'mailops-service','member','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed service principal");
        let token = "hsmp_external_effect_service_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'mailops-service',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(service_id)
        .execute(&pool)
        .await
        .expect("seed token");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','mailops-service',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::SCOPE_TOOLS)
        .bind(grantor_id)
        .bind(service_id)
        .execute(&pool)
        .await
        .expect("seed delegation");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "mailops-service".into(),
            platform_authority: false,
        };
        let request = || {
            let state = state.clone();
            let headers = headers.clone();
            let admission = admission.clone();
            async move {
                request_external_effect_approval(
                    State(state),
                    Path(company_id),
                    headers,
                    Extension(admission),
                    Json(ExternalEffectApprovalBody {
                        approval_key: KEY.to_string(),
                        tool_name: "sales.crm_write".to_string(),
                        summary: "Update deal 42 stage to won".to_string(),
                        requester_ref: Some("appr-1".to_string()),
                    }),
                )
                .await
                .expect("external approval request")
                .0
            }
        };

        assert_eq!(
            request().await,
            StatusCode::PRECONDITION_REQUIRED,
            "nothing runs before a person decides"
        );
        decide(&pool, company_id, "operator:alice", "approve")
            .await
            .expect("a person approves");
        assert_eq!(request().await, StatusCode::OK, "the approved effect runs");
        assert_eq!(
            request().await,
            StatusCode::PRECONDITION_REQUIRED,
            "the grant is single-use"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_model_driven_principal_cannot_decide_an_approval(pool: PgPool) {
        let company_id = seed_company(&pool, "tool-approval-agent-decider").await;
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'sales-bot','member','active','claude')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed model-backed agent");
        let run_id = Uuid::new_v4();
        admit_tool_call(
            &pool,
            company_id,
            run_id,
            None,
            KEY,
            "send_email",
            "tool=send_email",
        )
        .await
        .expect("admit");

        for agent in ["sales-bot", "run:00000000-0000-0000-0000-000000000099"] {
            let refused = decide(&pool, company_id, agent, "approve").await;
            assert_eq!(
                refused,
                Err(StatusCode::FORBIDDEN),
                "{agent} must not be able to approve another run's call"
            );
        }
        let still_pending: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND subject_id=$2",
        )
        .bind(company_id)
        .bind(KEY)
        .fetch_one(&pool)
        .await
        .expect("load request");
        assert_eq!(
            still_pending, "pending",
            "a refused decider decides nothing"
        );

        decide(&pool, company_id, "operator:alice", "approve")
            .await
            .expect("a person can still approve");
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
