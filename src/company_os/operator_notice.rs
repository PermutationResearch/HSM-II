//! Operator notice targets: the registered internal gateway threads that
//! automated Company OS code may notify.
//!
//! Bead: `hsm-operator-notice-targets-n5xe`. Design:
//! `docs/plans/2026-09-30-proactive-check-and-quiet-outcome.md` (phase 2).
//!
//! A proactive trigger check with a `notify` block names a target by id. The
//! target must have been registered by an active human owner/admin, binds one
//! existing `company_gateway_threads` row, and can be revoked. Automated code
//! can therefore only ever reach a thread a human chose; it cannot name an
//! arbitrary external recipient.
//!
//! Delivery reuses the gateway's own `queue_outbound_tx`, so connector policy,
//! idempotency, thread binding and approval apply unchanged: email always
//! produces a pending approval, and chat platforms follow their connector's
//! `send_requires_approval` policy.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use company_os_core::trigger_check::TriggerCheckSpec;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::gateway::{
    bounded_gateway_text, outbound_idempotency_key, queue_outbound_tx, GatewayPlatform,
    OutboundQueued, OutboundRequest,
};
use super::http_api::VerifiedMutationAdmission;
use super::trigger_check::{AttemptOutcome, CheckEvaluation};
use super::work_package_governance::{with_governance, SCOPE_CONNECTORS};

/// Actor recorded on notices queued by the trigger loops.
const NOTICE_ACTOR: &str = "trigger_worker";
/// Platforms whose threads may be registered as notice targets.
const NOTICE_PLATFORMS: [&str; 4] = ["telegram", "slack", "discord", "email"];
const MAX_LABEL_CHARS: usize = 120;

type ApiError = (StatusCode, Json<Value>);

fn db_error(context: &str, error: sqlx::Error) -> ApiError {
    tracing::warn!(target: "hsm_operator_notice", %error, "{context}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("{context}: {error}") })),
    )
}

fn bad_request(message: impl Into<String>) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

/// Active human owner/admin. `adapter_type IS NULL` excludes model-backed
/// agents, so an agent holding an owner-titled row cannot register targets.
async fn require_owner_or_admin_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
) -> Result<(), ApiError> {
    let allowed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_error("operator notice owner/admin guard", e))?;
    if !allowed {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "an active human owner/admin is required to manage operator notice targets",
                "code": "owner_admin_authority_required",
            })),
        ));
    }
    Ok(())
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct NoticeTargetRow {
    id: Uuid,
    company_id: Uuid,
    thread_id: Uuid,
    label: String,
    status: String,
    registered_by: String,
    revoked_by: Option<String>,
    created_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
    platform: String,
    external_thread_id: String,
}

const TARGET_COLUMNS_SQL: &str = r#"t.id, t.company_id, t.thread_id, t.label, t.status,
           t.registered_by, t.revoked_by, t.created_at, t.revoked_at,
           th.platform, th.external_thread_id
      FROM company_operator_notice_targets t
      JOIN company_gateway_threads th
        ON th.company_id = t.company_id AND th.id = t.thread_id"#;

async fn insert_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    target_id: Uuid,
    payload: Value,
) -> Result<(), ApiError> {
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, 'operator_notice_target', $4, $5, 'info', 'system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(target_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map_err(|e| db_error("operator notice receipt", e))?;
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterTargetBody {
    thread_id: Uuid,
    label: String,
}

async fn post_register_target(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<RegisterTargetBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    let label = body.label.trim().to_string();
    if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS {
        return Err(bad_request(format!(
            "label must be 1 to {MAX_LABEL_CHARS} characters"
        )));
    }
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_error("operator notice transaction", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CONNECTORS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_CONNECTORS,
    )
    .await?;
    require_owner_or_admin_tx(&mut tx, company_id, &actor).await?;
    let thread: Option<(String, String)> = sqlx::query_as(
        r#"SELECT platform, status FROM company_gateway_threads
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(body.thread_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_error("operator notice thread lookup", e))?;
    let Some((platform, thread_status)) = thread else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "gateway thread not found for this company" })),
        ));
    };
    if thread_status != "active" {
        return Err(bad_request("gateway thread is not active"));
    }
    if !NOTICE_PLATFORMS.contains(&platform.as_str()) {
        return Err(bad_request(format!(
            "platform `{platform}` cannot receive operator notices; use one of {}",
            NOTICE_PLATFORMS.join(", ")
        )));
    }
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_operator_notice_targets
               (company_id, thread_id, label, registered_by)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT (company_id, thread_id) WHERE status = 'active' DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.thread_id)
    .bind(&label)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_error("operator notice target insert", e))?;
    let Some(target_id) = inserted else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "this thread is already an active operator notice target" })),
        ));
    };
    insert_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "operator_notice_target_registered",
        target_id,
        with_governance(
            json!({ "thread_id": body.thread_id, "platform": platform, "label": label }),
            &governance,
        ),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_error("operator notice commit", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": target_id,
            "thread_id": body.thread_id,
            "platform": platform,
            "label": label,
            "status": "active",
        })),
    ))
}

async fn post_revoke_target(
    State(st): State<ConsoleState>,
    Path((company_id, target_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_error("operator notice transaction", e))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CONNECTORS).await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        SCOPE_CONNECTORS,
    )
    .await?;
    require_owner_or_admin_tx(&mut tx, company_id, &actor).await?;
    let revoked = sqlx::query(
        r#"UPDATE company_operator_notice_targets
           SET status = 'revoked', revoked_by = $3, revoked_at = now(), updated_at = now()
           WHERE company_id = $1 AND id = $2 AND status = 'active'"#,
    )
    .bind(company_id)
    .bind(target_id)
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_error("operator notice revoke", e))?;
    if revoked.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "no active operator notice target with this id" })),
        ));
    }
    insert_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "operator_notice_target_revoked",
        target_id,
        with_governance(json!({ "target_id": target_id }), &governance),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_error("operator notice commit", e))?;
    Ok(Json(json!({ "id": target_id, "status": "revoked" })))
}

async fn get_targets(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| db_error("operator notice read transaction", e))?;
    let rows = sqlx::query_as::<_, NoticeTargetRow>(&format!(
        "SELECT {TARGET_COLUMNS_SQL} WHERE t.company_id = $1 ORDER BY t.created_at DESC LIMIT 200"
    ))
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_error("operator notice list", e))?;
    let _ = tx.rollback().await;
    Ok(Json(json!({ "targets": rows })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/operator-notice-targets",
            get(get_targets).post(post_register_target),
        )
        .route(
            "/api/company/companies/:company_id/operator-notice-targets/:target_id/revoke",
            post(post_revoke_target),
        )
}

/// Install-time validation for a subscription's `filter_spec.check`: the
/// block must parse, and a `notify` target must be an active registered
/// target of this company. Called inside the installing transaction.
pub(crate) async fn validate_subscription_check_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    filter_spec: &Value,
) -> Result<(), ApiError> {
    let spec = TriggerCheckSpec::from_filter_spec(filter_spec)
        .map_err(|error| bad_request(error.to_string()))?;
    let Some(notify) = spec.and_then(|spec| spec.notify) else {
        return Ok(());
    };
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| db_error("operator notice tenant context", e))?;
    let registered: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM company_operator_notice_targets
               WHERE company_id = $1 AND id = $2 AND status = 'active')"#,
    )
    .bind(company_id)
    .bind(notify.target_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| db_error("operator notice target lookup", e))?;
    if !registered {
        return Err(bad_request(format!(
            "check.notify.target_id {} is not an active operator notice target of this company",
            notify.target_id
        )));
    }
    Ok(())
}

fn compose_notice(headline: &str, eval: &CheckEvaluation) -> String {
    let when = &eval.spec.escalate_when;
    let op = match when.op {
        company_os_core::trigger_check::CompareOp::Gt => ">",
        company_os_core::trigger_check::CompareOp::Gte => ">=",
        company_os_core::trigger_check::CompareOp::Lt => "<",
        company_os_core::trigger_check::CompareOp::Lte => "<=",
        company_os_core::trigger_check::CompareOp::Eq => "=",
        company_os_core::trigger_check::CompareOp::Ne => "!=",
    };
    let count = eval
        .probe
        .as_ref()
        .map(|probe| probe.count.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    format!(
        "{headline}\n{query}: {count} (alert when {op} {value})\nChecked {checked}",
        query = eval.spec.query.name(),
        value = when.value,
        checked = eval.checked_at.format("%Y-%m-%d %H:%M UTC"),
    )
}

/// Queue one operator notice for a `Notify` check outcome and record the
/// attempt, all in one tenant transaction.
///
/// `Ok` means the occurrence is handled: the message was queued, reused, or
/// is waiting on a human approval (email always, chat by connector policy).
/// `Err` means nothing was queued; the caller escalates instead, so a broken
/// notice path never hides the work.
pub(crate) async fn deliver_check_notice(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    headline: &str,
    eval: &CheckEvaluation,
) -> Result<Value, String> {
    let target_id = eval
        .spec
        .notify
        .ok_or_else(|| "check has no notify target".to_string())?
        .target_id;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| format!("notice transaction: {e}"))?;
    let target: Option<(String, String, String, Uuid)> = sqlx::query_as(
        r#"SELECT th.platform, th.external_workspace_id, th.external_thread_id, th.task_id
           FROM company_operator_notice_targets t
           JOIN company_gateway_threads th
             ON th.company_id = t.company_id AND th.id = t.thread_id
           WHERE t.company_id = $1 AND t.id = $2
             AND t.status = 'active' AND th.status = 'active'"#,
    )
    .bind(company_id)
    .bind(target_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| format!("notice target lookup: {e}"))?;
    let Some((platform, workspace_id, thread_id, task_id)) = target else {
        return Err(format!(
            "operator notice target {target_id} is not active for this company"
        ));
    };
    let platform = GatewayPlatform::parse(&platform)?;
    let text = bounded_gateway_text(&compose_notice(headline, eval))
        .map_err(|(_, Json(body))| body.to_string())?;
    // One notice per checked occurrence; a retry of the same occurrence
    // reuses the queued row instead of sending twice.
    let request_key = format!(
        "trigger-check:{subscription_id}:{}",
        eval.checked_at.to_rfc3339()
    );
    let idempotency_key =
        outbound_idempotency_key(platform, &workspace_id, &thread_id, &request_key)?;
    let artifact_refs: Vec<String> = Vec::new();
    let request = OutboundRequest {
        platform,
        connector_key: None,
        external_workspace_id: &workspace_id,
        external_thread_id: &thread_id,
        task_id,
        text: &text,
        artifact_refs: &artifact_refs,
        idempotency_key: &idempotency_key,
    };
    let governance = json!({
        "auth_mode": "system_worker",
        "worker": NOTICE_ACTOR,
        "subscription_id": subscription_id,
        "operator_notice_target_id": target_id,
    });
    let queued = queue_outbound_tx(&mut tx, company_id, NOTICE_ACTOR, &governance, &request)
        .await
        .map_err(|(status, Json(body))| format!("gateway refused notice ({status}): {body}"))?;
    let (status, gateway) = match queued {
        OutboundQueued::Queued(body) => ("queued", body),
        OutboundQueued::Reused(body) => ("reused", body),
        OutboundQueued::ApprovalPending(body) => ("approval_required", body),
        OutboundQueued::ApprovalRejected(body) => ("approval_rejected", body),
    };
    let notice = json!({
        "status": status,
        "target_id": target_id,
        "platform": platform.as_str(),
        "gateway": gateway,
    });
    super::trigger_check::record_attempt_tx(
        &mut tx,
        company_id,
        subscription_id,
        AttemptOutcome::Notified,
        Some(eval),
    )
    .await
    .map_err(|e| format!("notice attempt record: {e}"))?;
    sqlx::query(
        r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
           VALUES ($1, $2, 'notified', $3)"#,
    )
    .bind(company_id)
    .bind(subscription_id)
    .bind(SqlxJson(
        json!({ "check": eval.summary(), "notice": notice }),
    ))
    .execute(&mut *tx)
    .await
    .map_err(|e| format!("notice log: {e}"))?;
    tx.commit()
        .await
        .map_err(|e| format!("notice commit: {e}"))?;
    Ok(notice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use company_os_core::trigger_check::{decide, fingerprint_ids, CheckState, ProbeResult};

    struct Fixture {
        company_id: Uuid,
        subscription_id: Uuid,
        thread_id: Uuid,
        target_id: Uuid,
    }

    async fn seed(pool: &PgPool, slug: &str, policy: Value) -> Fixture {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id, title, specification, display_number) VALUES ($1, 'Ops', 'ops thread', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        let thread_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_gateway_threads
                   (company_id, platform, external_workspace_id, external_thread_id, task_id)
               VALUES ($1, 'telegram', 'ws-1', 'chat-1', $2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("thread");
        sqlx::query(
            r#"INSERT INTO company_connectors (company_id, connector_key, label, provider_key, policy, status)
               VALUES ($1, 'telegram-ops', 'Telegram ops', 'telegram', $2, 'connected')"#,
        )
        .bind(company_id)
        .bind(SqlxJson(policy))
        .execute(pool)
        .await
        .expect("connector");
        let target_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_operator_notice_targets (company_id, thread_id, label, registered_by)
               VALUES ($1, $2, 'Ops chat', 'owner') RETURNING id"#,
        )
        .bind(company_id)
        .bind(thread_id)
        .fetch_one(pool)
        .await
        .expect("target");
        let subscription_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, event_type, trigger_kind,
                filter_spec, action_type, status, created_by)
               VALUES ($1, 'test', 'test', 'poll', 'poll', '{}'::jsonb, 'create_task', 'active', 'test')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("subscription");
        Fixture {
            company_id,
            subscription_id,
            thread_id,
            target_id,
        }
    }

    fn notify_eval(target_id: Uuid) -> CheckEvaluation {
        let spec = TriggerCheckSpec::parse(&json!({
            "schema": company_os_core::trigger_check::TRIGGER_CHECK_SCHEMA_V1,
            "probe": { "kind": "ledger_count", "query": "approvals_pending", "args": { "older_than_hours": 4 } },
            "escalate_when": { "op": "gt", "value": 0 },
            "notify": { "target_id": target_id }
        }))
        .expect("spec");
        let probe = ProbeResult {
            count: 2,
            fingerprint: fingerprint_ids(["a", "b"]),
        };
        let checked_at = Utc::now();
        let decision = decide(
            &spec,
            Ok(&probe),
            &CheckState::default(),
            checked_at.timestamp(),
        );
        CheckEvaluation {
            spec,
            probe: Some(probe),
            decision,
            checked_at,
        }
    }

    async fn scalar(pool: &PgPool, sql: &str, id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("scalar")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn notice_to_registered_thread_queues_once_with_receipt(pool: PgPool) {
        let f = seed(&pool, "notice-queued", json!({ "outbound_enabled": true })).await;
        let eval = notify_eval(f.target_id);

        let first =
            deliver_check_notice(&pool, f.company_id, f.subscription_id, "Approvals", &eval)
                .await
                .expect("notice queued");
        assert_eq!(first["status"], "queued");
        let retry =
            deliver_check_notice(&pool, f.company_id, f.subscription_id, "Approvals", &eval)
                .await
                .expect("retry of the same occurrence");
        assert_eq!(
            retry["status"], "reused",
            "same occurrence must not send twice"
        );

        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM company_gateway_outbox WHERE company_id = $1",
                f.company_id
            )
            .await,
            1
        );
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM governance_events WHERE company_id = $1 AND action = 'gateway_outbound_queued' AND actor = 'trigger_worker'",
                f.company_id
            )
            .await,
            1
        );
        let thread_of_outbox: Uuid = sqlx::query_scalar(
            "SELECT thread_id FROM company_gateway_outbox WHERE company_id = $1",
        )
        .bind(f.company_id)
        .fetch_one(&pool)
        .await
        .expect("outbox row");
        assert_eq!(
            thread_of_outbox, f.thread_id,
            "only the registered thread is reachable"
        );
        let attempt: String = sqlx::query_scalar(
            "SELECT last_attempt_outcome FROM company_trigger_delivery_state WHERE subscription_id = $1",
        )
        .bind(f.subscription_id)
        .fetch_one(&pool)
        .await
        .expect("state");
        assert_eq!(attempt, "notified");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn connector_requiring_approval_leaves_a_pending_request_and_no_send(pool: PgPool) {
        let f = seed(
            &pool,
            "notice-approval",
            json!({ "outbound_enabled": true, "send_requires_approval": true }),
        )
        .await;
        let notice = deliver_check_notice(
            &pool,
            f.company_id,
            f.subscription_id,
            "Approvals",
            &notify_eval(f.target_id),
        )
        .await
        .expect("handled");
        assert_eq!(notice["status"], "approval_required");
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM company_gateway_outbox WHERE company_id = $1",
                f.company_id
            )
            .await,
            0,
            "nothing is queued before a human approves"
        );
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM company_approval_requests WHERE company_id = $1 AND status = 'pending'",
                f.company_id
            )
            .await,
            1
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoked_target_refuses_so_the_caller_escalates(pool: PgPool) {
        let f = seed(&pool, "notice-revoked", json!({ "outbound_enabled": true })).await;
        sqlx::query(
            "UPDATE company_operator_notice_targets SET status = 'revoked', revoked_at = now(), revoked_by = 'owner' WHERE id = $1",
        )
        .bind(f.target_id)
        .execute(&pool)
        .await
        .expect("revoke");
        let result = deliver_check_notice(
            &pool,
            f.company_id,
            f.subscription_id,
            "Approvals",
            &notify_eval(f.target_id),
        )
        .await;
        assert!(result.is_err(), "a revoked target must not receive notices");
        assert_eq!(
            scalar(
                &pool,
                "SELECT count(*) FROM company_gateway_outbox WHERE company_id = $1",
                f.company_id
            )
            .await,
            0
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn install_validation_requires_a_registered_target(pool: PgPool) {
        let f = seed(
            &pool,
            "notice-validate",
            json!({ "outbound_enabled": true }),
        )
        .await;
        let check = |target: Uuid| {
            json!({
                "check": {
                    "schema": company_os_core::trigger_check::TRIGGER_CHECK_SCHEMA_V1,
                    "probe": { "kind": "ledger_count", "query": "trigger_errors" },
                    "escalate_when": { "op": "gt", "value": 0 },
                    "notify": { "target_id": target }
                }
            })
        };
        let mut tx = pool.begin().await.expect("tx");
        assert!(
            validate_subscription_check_tx(&mut tx, f.company_id, &check(f.target_id))
                .await
                .is_ok()
        );
        let (status, _) =
            validate_subscription_check_tx(&mut tx, f.company_id, &check(Uuid::new_v4()))
                .await
                .expect_err("unregistered target");
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            validate_subscription_check_tx(&mut tx, f.company_id, &json!({ "interval_sec": 60 }))
                .await
                .is_ok(),
            "subscriptions without a check are unaffected"
        );
        assert!(validate_subscription_check_tx(
            &mut tx,
            f.company_id,
            &json!({ "check": { "schema": "v0" } })
        )
        .await
        .is_err());
    }

    #[test]
    fn notice_text_names_the_query_count_and_threshold() {
        let eval = notify_eval(Uuid::nil());
        let text = compose_notice("Approvals waiting", &eval);
        assert!(text.starts_with("Approvals waiting\n"));
        assert!(
            text.contains("approvals_pending: 2 (alert when > 0)"),
            "{text}"
        );
    }
}
