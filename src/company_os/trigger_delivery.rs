//! Trigger subscription delivery — poll/schedule (automation tick), webhooks, and manual fire.
//!
//! Supported `action_type`:
//! - `create_task` (`action_payload.title`, optional `specification`, `owner_persona`, …).
//! - `company_script_run` — run an operator-placed script with zero model calls and post
//!   its stdout to a broadcast channel; see [`super::script_run`]. Scheduled runs are
//!   spawned off the automation tick so a slow script cannot stall it.
//!
//! `filter_spec.cron` — 5/6-field cron expression for poll/schedule deliveries; takes
//! precedence over `interval_sec`. Measured from the last delivery, else from creation, so
//! a new subscription does not replay past occurrences; missed occurrences collapse to one.
//! `filter_spec.interval_sec` — minimum seconds between poll/schedule deliveries (default 300, min 30).
//! `filter_spec.webhook_secret` — required for unauthenticated webhook ingress (header `X-Company-OS-Trigger-Secret`).

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::next_task_display_number_tx;
use super::script_run::{self, InFlight, ScriptRunConfig, ScriptRunRequest};
use super::work_package_governance::{
    redact_secret_text, redact_text, redact_value, with_governance,
};
use super::{no_db, verify_company};

#[derive(Clone, Debug, Default)]
pub struct TriggerDeliveryContext {
    pub event_payload: Option<Value>,
    /// When true, skip interval gating (manual/webhook).
    pub force: bool,
    /// Set by the authenticated manual route so the task insert and its
    /// governance receipt share one transaction. Scheduler/webhook callers
    /// leave these unset and retain their existing system delivery event.
    pub authenticated_actor: Option<String>,
    pub governance: Option<Value>,
    /// Identity of one inbound delivery (provider delivery id, or a digest of
    /// the payload). A repeat inside [`DELIVERY_DEDUPE_WINDOW_DAYS`] creates no
    /// second task.
    pub delivery_key: Option<String>,
}

/// How long a delivery key suppresses a repeat delivery of the same event.
const DELIVERY_DEDUPE_WINDOW_DAYS: i32 = 7;

#[derive(Clone, Debug)]
pub struct TriggerDeliveryOutcome {
    pub outcome: String,
    pub detail: Value,
    pub task_id: Option<Uuid>,
}

#[derive(sqlx::FromRow, Clone)]
pub(crate) struct TriggerSubRow {
    id: Uuid,
    company_id: Uuid,
    trigger_kind: String,
    action_type: String,
    action_payload: SqlxJson<Value>,
    filter_spec: SqlxJson<Value>,
    last_delivered_at: Option<chrono::DateTime<chrono::Utc>>,
    status: String,
    created_at: DateTime<Utc>,
    last_error: Option<String>,
}

async fn log_delivery(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    outcome: &str,
    detail: Value,
) {
    let _ = sqlx::query(
        r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
           VALUES ($1, $2, $3, $4)"#,
    )
    .bind(company_id)
    .bind(subscription_id)
    .bind(outcome)
    .bind(SqlxJson(detail))
    .execute(pool)
    .await;
}

async fn emit_governance_trigger(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    action: &str,
    payload: Value,
) {
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'trigger_worker', $2, 'trigger_subscription', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(subscription_id.to_string())
    .bind(SqlxJson(payload))
    .execute(pool)
    .await;
}

fn interval_due(sub: &TriggerSubRow) -> bool {
    let interval_sec = sub
        .filter_spec
        .0
        .get("interval_sec")
        .and_then(|v| v.as_u64())
        .unwrap_or(300)
        .max(30);
    match sub.last_delivered_at {
        None => true,
        Some(last) => last + chrono::Duration::seconds(interval_sec as i64) <= Utc::now(),
    }
}

/// Poll/schedule due-ness: `filter_spec.cron` when present, else `interval_sec`.
/// An unparseable cron is never due; creation rejects one up front.
fn schedule_due(sub: &TriggerSubRow, now: DateTime<Utc>) -> bool {
    let Some(cron_text) = sub.filter_spec.0.get("cron").and_then(|v| v.as_str()) else {
        return interval_due(sub);
    };
    let Some(expr) = super::daemon_scheduler::extract_cron_expr(cron_text) else {
        return false;
    };
    let Ok(schedule) = <cron::Schedule as std::str::FromStr>::from_str(&expr) else {
        return false;
    };
    let watermark = sub.last_delivered_at.unwrap_or(sub.created_at);
    super::daemon_scheduler::due_occurrence(&schedule, watermark, now).is_some()
}

/// Validate a subscription's schedule filter at creation time.
pub(crate) fn validate_schedule_filter(filter_spec: Option<&Value>) -> Result<(), String> {
    match filter_spec.and_then(|spec| spec.get("cron")) {
        None | Some(Value::Null) => Ok(()),
        Some(value) => value
            .as_str()
            .and_then(super::daemon_scheduler::extract_cron_expr)
            .map(|_| ())
            .ok_or_else(|| {
                "filter_spec.cron must be a 5- or 6-field cron expression, e.g. \"0 9 * * *\""
                    .into()
            }),
    }
}

async fn load_subscription(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
) -> Result<Option<TriggerSubRow>, sqlx::Error> {
    sqlx::query_as::<_, TriggerSubRow>(
        r#"SELECT id, company_id, trigger_kind, action_type, action_payload, filter_spec,
                  last_delivered_at, status, created_at, last_error
           FROM company_trigger_subscriptions
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(subscription_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

async fn load_subscription_by_id(
    pool: &PgPool,
    subscription_id: Uuid,
) -> Result<Option<TriggerSubRow>, sqlx::Error> {
    sqlx::query_as::<_, TriggerSubRow>(
        r#"SELECT id, company_id, trigger_kind, action_type, action_payload, filter_spec,
                  last_delivered_at, status, created_at, last_error
           FROM company_trigger_subscriptions
           WHERE id = $1"#,
    )
    .bind(subscription_id)
    .fetch_optional(pool)
    .await
}

/// Authorize webhook ingress against the subscription's shared secret.
///
/// This is the ONLY credential check on `POST /api/company/webhooks/triggers/:id`:
/// that path is deliberately exempt from the Company API transport bearer in
/// `http_ops::require_company_api_transport`, because webhook senders cannot hold
/// it. Two properties therefore matter and are covered by the tests below.
///
/// It fails closed. A subscription with no `filter_spec.webhook_secret`, or an
/// empty/whitespace one, authorizes nothing - an unconfigured subscription must
/// not become an open ingress.
///
/// It compares in constant time. Ordinary `==` on `&str` short-circuits at the
/// first differing byte, which turns a caller who can time many requests against
/// a known subscription id into a byte-at-a-time oracle for the secret. The
/// transport bearer in `http_ops` has always used the constant-time comparison;
/// this path used `==` only because no crate-visible helper existed to reach for.
fn webhook_secret_matches(
    filter_spec: &Value,
    headers: &HeaderMap,
    body_secret: Option<&str>,
) -> bool {
    let expected = filter_spec
        .get("webhook_secret")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(expected) = expected else {
        return false;
    };
    let expected = expected.as_bytes();
    let header_matches = headers
        .get("x-company-os-trigger-secret")
        .or_else(|| headers.get("X-Company-OS-Trigger-Secret"))
        .and_then(|h| h.to_str().ok())
        .map(str::trim)
        .is_some_and(|presented| {
            super::http_ops::constant_time_eq_bytes(presented.as_bytes(), expected)
        });
    let body_matches = body_secret.map(str::trim).is_some_and(|presented| {
        super::http_ops::constant_time_eq_bytes(presented.as_bytes(), expected)
    });
    header_matches || body_matches
}

/// Task created by an earlier successful delivery of the same key, if any.
/// Holds a transaction-scoped lock on the key so concurrent repeats serialize.
async fn prior_delivery_tx(
    tx: &mut Transaction<'_, Postgres>,
    sub: &TriggerSubRow,
    key: &str,
) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("trigger_delivery:{}:{key}", sub.id))
        .execute(&mut **tx)
        .await?;
    sqlx::query_scalar(
        r#"SELECT detail->'task_id' FROM company_trigger_delivery_log
           WHERE subscription_id=$1 AND outcome='success'
             AND detail->>'delivery_key'=$2
             AND created_at > now() - make_interval(days => $3)
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(sub.id)
    .bind(key)
    .bind(DELIVERY_DEDUPE_WINDOW_DAYS)
    .fetch_optional(&mut **tx)
    .await
}

/// Delivery identity for a webhook: the sender's delivery id when it sends
/// one, otherwise a digest of the event payload, so a sender's retry of the
/// same event is recognized either way.
fn webhook_delivery_key(headers: &HeaderMap, event: Option<&Value>) -> Option<String> {
    const DELIVERY_ID_HEADERS: &[&str] = &[
        "x-company-os-delivery-id",
        "x-github-delivery",
        "x-delivery-id",
        "idempotency-key",
    ];
    for name in DELIVERY_ID_HEADERS {
        if let Some(id) = headers
            .get(*name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|id| !id.is_empty() && id.len() <= 256)
        {
            return Some(format!("header:{name}:{id}"));
        }
    }
    let event = event?;
    use sha2::{Digest, Sha256};
    Some(format!(
        "payload:sha256:{:x}",
        Sha256::digest(event.to_string().as_bytes())
    ))
}

pub(crate) async fn deliver_subscription(
    pool: &PgPool,
    sub: &TriggerSubRow,
    ctx: TriggerDeliveryContext,
) -> TriggerDeliveryOutcome {
    if sub.status != "active" {
        let detail = json!({ "reason": "subscription_not_active", "status": sub.status });
        log_delivery(pool, sub.company_id, sub.id, "skipped", detail.clone()).await;
        return TriggerDeliveryOutcome {
            outcome: "skipped".into(),
            detail,
            task_id: None,
        };
    }

    if !ctx.force
        && matches!(sub.trigger_kind.as_str(), "poll" | "schedule")
        && !schedule_due(sub, Utc::now())
    {
        let detail = json!({ "reason": "interval_not_elapsed" });
        return TriggerDeliveryOutcome {
            outcome: "skipped".into(),
            detail,
            task_id: None,
        };
    }

    if script_run::is_script_run(&sub.action_type) {
        return deliver_script_run_now(pool, sub, ctx, &ScriptRunConfig::from_env()).await;
    }

    if !sub.action_type.trim().eq_ignore_ascii_case("create_task") {
        let detail = json!({
            "reason": "unsupported_action_type",
            "action_type": sub.action_type,
        });
        log_delivery(pool, sub.company_id, sub.id, "skipped", detail.clone()).await;
        return TriggerDeliveryOutcome {
            outcome: "skipped".into(),
            detail,
            task_id: None,
        };
    }

    let mut title = sub
        .action_payload
        .0
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Trigger task")
        .trim()
        .to_string();
    if title.is_empty() {
        title = "Trigger task".into();
    }
    title = redact_secret_text(&title);

    let mut spec = sub
        .action_payload
        .0
        .get("specification")
        .and_then(|v| v.as_str())
        .unwrap_or("Automated task from connector trigger subscription.")
        .to_string();
    if let Some(ref event) = ctx.event_payload {
        if !event.is_null() {
            let event = redact_value(event);
            let rendered =
                serde_json::to_string_pretty(&event).unwrap_or_else(|_| event.to_string());
            spec.push_str("\n\n## Trigger event\n");
            spec.push_str(&super::task_note_fence::render_untrusted_event(
                &format!("{} trigger subscription {}", sub.trigger_kind, sub.id),
                &rendered,
            ));
        }
    }
    spec = redact_secret_text(&spec);

    let owner = sub
        .action_payload
        .0
        .get("owner_persona")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(redact_text);
    let checked = sub
        .action_payload
        .0
        .get("checked_out_by")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(redact_text);
    let priority = sub
        .action_payload
        .0
        .get("priority")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .clamp(-1000, 1000) as i32;

    let mut tx: Transaction<'_, Postgres> = match pool.begin().await {
        Ok(t) => t,
        Err(e) => {
            let msg = e.to_string();
            log_delivery(
                pool,
                sub.company_id,
                sub.id,
                "error",
                json!({ "error": msg }),
            )
            .await;
            return TriggerDeliveryOutcome {
                outcome: "error".into(),
                detail: json!({ "error": msg }),
                task_id: None,
            };
        }
    };

    if let Some(key) = ctx.delivery_key.as_deref() {
        match prior_delivery_tx(&mut tx, sub, key).await {
            Ok(None) => {}
            Ok(Some(prior_task)) => {
                let _ = tx.rollback().await;
                let detail = json!({
                    "reason": "duplicate_delivery",
                    "delivery_key": key,
                    "task_id": prior_task,
                });
                log_delivery(pool, sub.company_id, sub.id, "skipped", detail.clone()).await;
                return TriggerDeliveryOutcome {
                    outcome: "skipped".into(),
                    detail,
                    task_id: None,
                };
            }
            Err(e) => {
                let msg = e.to_string();
                let _ = tx.rollback().await;
                log_delivery(
                    pool,
                    sub.company_id,
                    sub.id,
                    "error",
                    json!({ "error": msg }),
                )
                .await;
                return TriggerDeliveryOutcome {
                    outcome: "error".into(),
                    detail: json!({ "error": msg }),
                    task_id: None,
                };
            }
        }
    }

    let display_n = match next_task_display_number_tx(&mut tx, sub.company_id).await {
        Ok(n) => n,
        Err(e) => {
            let msg = e.to_string();
            let _ = tx.rollback().await;
            log_delivery(
                pool,
                sub.company_id,
                sub.id,
                "error",
                json!({ "error": msg }),
            )
            .await;
            return TriggerDeliveryOutcome {
                outcome: "error".into(),
                detail: json!({ "error": msg }),
                task_id: None,
            };
        }
    };

    let insert_res: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        r#"INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title,
              specification, workspace_attachment_paths, capability_refs,
              owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
              blocked_by_task_id, due_at, display_number, priority)
           VALUES ($1, NULL, NULL, $2::jsonb, $3, $4, '[]'::jsonb, '[]'::jsonb, $5, $6, NULL, NULL, NULL, NULL, $7, $8)
           RETURNING id"#,
    )
    .bind(sub.company_id)
    .bind(json!([]))
    .bind(&title)
    .bind(&spec)
    .bind(&owner)
    .bind(&checked)
    .bind(display_n)
    .bind(priority)
    .fetch_one(&mut *tx)
    .await;

    match insert_res {
        Ok(task_id) => {
            if let (Some(actor), Some(governance)) =
                (ctx.authenticated_actor.as_deref(), ctx.governance.as_ref())
            {
                let receipt = sqlx::query(
                    r#"INSERT INTO governance_events
                       (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
                       VALUES ($1, $2, 'trigger_subscription_delivered', 'trigger_subscription', $3, $4, 'info', 'system')"#,
                )
                .bind(sub.company_id)
                .bind(actor)
                .bind(sub.id.to_string())
                .bind(SqlxJson(with_governance(
                    json!({
                        "task_id": task_id,
                        "title": title,
                        "trigger_kind": sub.trigger_kind,
                    }),
                    governance,
                )))
                .execute(&mut *tx)
                .await;
                if let Err(error) = receipt {
                    let msg = error.to_string();
                    let _ = tx.rollback().await;
                    log_delivery(
                        pool,
                        sub.company_id,
                        sub.id,
                        "error",
                        json!({ "error": msg, "code": "trigger_receipt_failed" }),
                    )
                    .await;
                    return TriggerDeliveryOutcome {
                        outcome: "error".into(),
                        detail: json!({ "error": msg, "code": "trigger_receipt_failed" }),
                        task_id: None,
                    };
                }
            }
            // A keyed delivery records its success inside the task's transaction,
            // so a concurrent repeat (serialized on the key lock) sees it.
            if let Some(key) = ctx.delivery_key.as_deref() {
                let keyed_log = sqlx::query(
                    r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
                       VALUES ($1, $2, 'success', $3)"#,
                )
                .bind(sub.company_id)
                .bind(sub.id)
                .bind(SqlxJson(json!({
                    "task_id": task_id,
                    "title": title,
                    "trigger_kind": sub.trigger_kind,
                    "delivery_key": key,
                })))
                .execute(&mut *tx)
                .await;
                if let Err(error) = keyed_log {
                    let msg = error.to_string();
                    let _ = tx.rollback().await;
                    log_delivery(
                        pool,
                        sub.company_id,
                        sub.id,
                        "error",
                        json!({ "error": msg }),
                    )
                    .await;
                    return TriggerDeliveryOutcome {
                        outcome: "error".into(),
                        detail: json!({ "error": msg }),
                        task_id: None,
                    };
                }
            }
            if let Err(e) = tx.commit().await {
                let msg = e.to_string();
                log_delivery(
                    pool,
                    sub.company_id,
                    sub.id,
                    "error",
                    json!({ "error": msg }),
                )
                .await;
                return TriggerDeliveryOutcome {
                    outcome: "error".into(),
                    detail: json!({ "error": msg }),
                    task_id: None,
                };
            }
            let _ = sqlx::query(
                r#"UPDATE company_trigger_subscriptions
                   SET last_delivered_at = now(), last_error = NULL, updated_at = now()
                   WHERE id = $1"#,
            )
            .bind(sub.id)
            .execute(pool)
            .await;
            let detail = json!({
                "task_id": task_id,
                "title": title,
                "trigger_kind": sub.trigger_kind,
            });
            if ctx.delivery_key.is_none() {
                log_delivery(pool, sub.company_id, sub.id, "success", detail.clone()).await;
            }
            if ctx.authenticated_actor.is_none() {
                emit_governance_trigger(
                    pool,
                    sub.company_id,
                    sub.id,
                    "trigger_delivered",
                    json!({ "task_id": task_id, "title": title }),
                )
                .await;
            }
            tracing::info!(
                target: "hsm_trigger_delivery",
                subscription_id = %sub.id,
                company_id = %sub.company_id,
                task_id = %task_id,
                "delivered trigger → task"
            );
            TriggerDeliveryOutcome {
                outcome: "success".into(),
                detail,
                task_id: Some(task_id),
            }
        }
        Err(e) => {
            let _ = tx.rollback().await;
            let msg = e.to_string();
            let _ = sqlx::query(
                r#"UPDATE company_trigger_subscriptions
                   SET last_error = $2, updated_at = now()
                   WHERE id = $1"#,
            )
            .bind(sub.id)
            .bind(&msg)
            .execute(pool)
            .await;
            log_delivery(
                pool,
                sub.company_id,
                sub.id,
                "error",
                json!({ "error": msg }),
            )
            .await;
            emit_governance_trigger(
                pool,
                sub.company_id,
                sub.id,
                "trigger_delivery_failed",
                json!({ "error": msg }),
            )
            .await;
            tracing::warn!(
                target: "hsm_trigger_delivery",
                subscription_id = %sub.id,
                error = %msg,
                "trigger delivery failed"
            );
            TriggerDeliveryOutcome {
                outcome: "error".into(),
                detail: json!({ "error": msg }),
                task_id: None,
            }
        }
    }
}

/// Manual/webhook script run: executes inline so the caller gets the outcome.
async fn deliver_script_run_now(
    pool: &PgPool,
    sub: &TriggerSubRow,
    ctx: TriggerDeliveryContext,
    config: &ScriptRunConfig,
) -> TriggerDeliveryOutcome {
    let Some(guard) = InFlight::acquire(sub.id) else {
        let detail = json!({ "reason": "script_run_already_running" });
        log_delivery(pool, sub.company_id, sub.id, "skipped", detail.clone()).await;
        return TriggerDeliveryOutcome {
            outcome: "skipped".into(),
            detail,
            task_id: None,
        };
    };
    if let Err(e) = sqlx::query(
        r#"UPDATE company_trigger_subscriptions
           SET last_delivered_at = now(), updated_at = now()
           WHERE id = $1"#,
    )
    .bind(sub.id)
    .execute(pool)
    .await
    {
        let detail = json!({ "error": e.to_string() });
        log_delivery(pool, sub.company_id, sub.id, "error", detail.clone()).await;
        return TriggerDeliveryOutcome {
            outcome: "error".into(),
            detail,
            task_id: None,
        };
    }
    run_script_delivery(
        pool,
        sub,
        ctx.authenticated_actor.as_deref(),
        ctx.governance.as_ref(),
        config,
        guard,
    )
    .await
}

async fn run_script_delivery(
    pool: &PgPool,
    sub: &TriggerSubRow,
    actor: Option<&str>,
    governance: Option<&Value>,
    config: &ScriptRunConfig,
    _guard: InFlight,
) -> TriggerDeliveryOutcome {
    let result = script_run::run(
        pool,
        config,
        &ScriptRunRequest {
            company_id: sub.company_id,
            subscription_id: sub.id,
            trigger_kind: &sub.trigger_kind,
            action_payload: &sub.action_payload.0,
            previous_error: sub.last_error.as_deref(),
            actor: actor.unwrap_or("trigger_worker"),
            governance,
        },
    )
    .await;
    log_delivery(
        pool,
        sub.company_id,
        sub.id,
        result.outcome,
        result.detail.clone(),
    )
    .await;
    TriggerDeliveryOutcome {
        outcome: result.outcome.into(),
        detail: result.detail,
        task_id: None,
    }
}

/// Claim one scheduled occurrence: advance the watermark only if no other
/// console process advanced it since this tick read the row.
async fn claim_scheduled_occurrence(
    pool: &PgPool,
    subscription_id: Uuid,
    previous: Option<DateTime<Utc>>,
) -> Result<bool, sqlx::Error> {
    let claimed = sqlx::query(
        r#"UPDATE company_trigger_subscriptions
           SET last_delivered_at = now(), updated_at = now()
           WHERE id = $1 AND status = 'active'
             AND last_delivered_at IS NOT DISTINCT FROM $2"#,
    )
    .bind(subscription_id)
    .bind(previous)
    .execute(pool)
    .await?;
    Ok(claimed.rows_affected() == 1)
}

async fn spawn_scheduled_script_run(
    pool: &PgPool,
    sub: TriggerSubRow,
    config: &ScriptRunConfig,
    now: DateTime<Utc>,
) -> Option<JoinHandle<TriggerDeliveryOutcome>> {
    // Disabled on this host: not an attempted dispatch, so nothing is claimed
    // or receipted. A manual run-now still gets a reason-coded refusal.
    if !config.enabled || sub.status != "active" || !schedule_due(&sub, now) {
        return None;
    }
    let guard = InFlight::acquire(sub.id)?;
    match claim_scheduled_occurrence(pool, sub.id, sub.last_delivered_at).await {
        Ok(true) => {}
        Ok(false) => return None,
        Err(error) => {
            tracing::warn!(
                target: "hsm_trigger_delivery",
                subscription_id = %sub.id,
                %error,
                "script run claim failed"
            );
            return None;
        }
    }
    let pool = pool.clone();
    let config = config.clone();
    Some(tokio::spawn(async move {
        run_script_delivery(&pool, &sub, None, None, &config, guard).await
    }))
}

pub async fn trigger_subscription_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    // Script runs continue after their handles are dropped; the tick does not
    // wait for them.
    trigger_subscription_tick_with(pool, &ScriptRunConfig::from_env())
        .await
        .map(drop)
}

/// One automation pass. Returns the handles of script runs it spawned — the
/// awaitable completion seam for callers (and tests) that need the outcome.
pub(crate) async fn trigger_subscription_tick_with(
    pool: &PgPool,
    script_config: &ScriptRunConfig,
) -> Result<Vec<JoinHandle<TriggerDeliveryOutcome>>, sqlx::Error> {
    let subs = sqlx::query_as::<_, TriggerSubRow>(
        r#"SELECT id, company_id, trigger_kind, action_type, action_payload, filter_spec,
                  last_delivered_at, status, created_at, last_error
           FROM company_trigger_subscriptions
           WHERE status = 'active'
             AND trigger_kind IN ('poll', 'schedule')
           ORDER BY updated_at ASC
           LIMIT 25"#,
    )
    .fetch_all(pool)
    .await?;

    let now = Utc::now();
    let mut script_runs = Vec::new();
    for s in subs {
        if script_run::is_script_run(&s.action_type) {
            script_runs.extend(spawn_scheduled_script_run(pool, s, script_config, now).await);
            continue;
        }
        deliver_subscription(
            pool,
            &s,
            TriggerDeliveryContext {
                force: false,
                ..Default::default()
            },
        )
        .await;
    }

    Ok(script_runs)
}

#[derive(Deserialize)]
struct ManualDeliverBody {
    #[serde(default)]
    event: Option<Value>,
}

/// The manual trigger handler releases the central guard before entering the
/// delivery code. This short admission transaction preserves the canonical
/// company serialization and rechecks the principal; the delivery transaction
/// then owns its task/idempotency writes without holding a pooled connection
/// across any follow-up logging.
async fn admit_manual_trigger_delivery(
    st: &ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
) -> Result<(String, Value), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        admission.company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let result = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    Ok(result)
}

async fn post_manual_trigger_deliver(
    State(st): State<ConsoleState>,
    Path((company_id, subscription_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ManualDeliverBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let (actor, governance) =
        admit_manual_trigger_delivery(&st, &headers, &admission, company_id).await?;
    let Some(subscription) = load_subscription(pool, company_id, subscription_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?
    else {
        return Ok(Json(json!({
            "outcome": "skipped",
            "detail": {"reason":"subscription_not_found"},
            "task_id": null,
        })));
    };
    let result = deliver_subscription(
        pool,
        &subscription,
        TriggerDeliveryContext {
            event_payload: body.event,
            force: true,
            authenticated_actor: Some(actor),
            governance: Some(governance),
            // An operator's manual delivery is a deliberate act; it is never
            // collapsed into an earlier one.
            delivery_key: None,
        },
    )
    .await;
    Ok(Json(json!({
        "outcome": result.outcome,
        "detail": result.detail,
        "task_id": result.task_id,
    })))
}

#[derive(Deserialize)]
struct WebhookDeliverBody {
    #[serde(default)]
    secret: Option<String>,
    #[serde(flatten)]
    event: Value,
}

async fn post_webhook_trigger_deliver(
    State(st): State<ConsoleState>,
    Path(subscription_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<WebhookDeliverBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(sub) = load_subscription_by_id(pool, subscription_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "subscription not found" })),
        ));
    };

    if sub.trigger_kind != "webhook" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "subscription is not webhook kind",
                "trigger_kind": sub.trigger_kind,
            })),
        ));
    }

    let body_secret = body
        .secret
        .as_deref()
        .or_else(|| body.event.get("secret").and_then(|v| v.as_str()));
    if !webhook_secret_matches(&sub.filter_spec.0, &headers, body_secret) {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "invalid or missing webhook secret",
                "hint": "Set filter_spec.webhook_secret and send header X-Company-OS-Trigger-Secret",
            })),
        ));
    }

    let event_payload =
        if body.event.is_object() && body.event.as_object().is_some_and(|o| !o.is_empty()) {
            Some(body.event.clone())
        } else {
            None
        };

    let delivery_key = webhook_delivery_key(&headers, event_payload.as_ref());
    let result = deliver_subscription(
        pool,
        &sub,
        TriggerDeliveryContext {
            event_payload,
            force: true,
            delivery_key,
            ..Default::default()
        },
    )
    .await;

    Ok(Json(json!({
        "outcome": result.outcome,
        "detail": result.detail,
        "task_id": result.task_id,
    })))
}

/// Authenticated manual/operator delivery.
pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/trigger-subscriptions/:subscription_id/deliver",
        post(post_manual_trigger_deliver),
    )
}

/// Public webhook ingress (secret-validated per subscription).
pub fn public_webhook_router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/webhooks/triggers/:subscription_id",
        post(post_webhook_trigger_deliver),
    )
}

#[cfg(test)]
mod webhook_secret_tests {
    use super::*;

    const HEADER: &str = "x-company-os-trigger-secret";

    fn spec(secret: &str) -> Value {
        json!({ "webhook_secret": secret })
    }

    fn headers_with(secret: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(HEADER, secret.parse().expect("header value"));
        headers
    }

    /// Fail closed: an unconfigured subscription is not an open ingress.
    ///
    /// This is the property that matters most on this route, because it is the
    /// only credential check standing in front of it.
    #[test]
    fn unconfigured_secret_authorizes_nothing() {
        for filter_spec in [
            json!({}),
            json!({ "webhook_secret": "" }),
            json!({ "webhook_secret": "   " }),
            json!({ "webhook_secret": null }),
            json!({ "webhook_secret": 42 }),
        ] {
            assert!(
                !webhook_secret_matches(&filter_spec, &headers_with("anything"), Some("anything")),
                "unconfigured subscription authorized ingress: {filter_spec}"
            );
        }
    }

    #[test]
    fn correct_secret_is_accepted_from_either_header_or_body() {
        let spec = spec("s3cr3t");
        assert!(webhook_secret_matches(&spec, &headers_with("s3cr3t"), None));
        assert!(webhook_secret_matches(
            &spec,
            &HeaderMap::new(),
            Some("s3cr3t")
        ));
        // Surrounding whitespace is trimmed on both sides of the comparison.
        assert!(webhook_secret_matches(
            &spec,
            &headers_with("  s3cr3t  "),
            None
        ));
    }

    #[test]
    fn wrong_secret_is_rejected_from_both_sources() {
        let spec = spec("s3cr3t");
        for presented in ["", "s3cr3", "s3cr3t7", "S3CR3T", "wrong"] {
            assert!(
                !webhook_secret_matches(&spec, &headers_with(presented), None),
                "header {presented:?} was accepted"
            );
            assert!(
                !webhook_secret_matches(&spec, &HeaderMap::new(), Some(presented)),
                "body {presented:?} was accepted"
            );
        }
        assert!(!webhook_secret_matches(&spec, &HeaderMap::new(), None));
    }

    /// A wrong header must not be rescued or masked by the body fallback, and a
    /// wrong body must not veto a correct header.
    #[test]
    fn header_and_body_are_independent_paths() {
        let spec = spec("s3cr3t");
        assert!(webhook_secret_matches(
            &spec,
            &headers_with("s3cr3t"),
            Some("wrong")
        ));
        assert!(webhook_secret_matches(
            &spec,
            &headers_with("wrong"),
            Some("s3cr3t")
        ));
        assert!(!webhook_secret_matches(
            &spec,
            &headers_with("wrong"),
            Some("also-wrong")
        ));
    }

    /// The comparison is constant-time, so a secret that differs only in its
    /// last byte must be rejected exactly like one that differs in its first.
    /// This locks behavior, not timing - timing assertions are flaky and prove
    /// nothing on a loaded host. The constant-time property itself is enforced
    /// by review against `http_ops::constant_time_eq_bytes`.
    #[test]
    fn near_miss_secrets_are_rejected_regardless_of_where_they_diverge() {
        let spec = spec("abcdefghijklmnop");
        for presented in ["Xbcdefghijklmnop", "abcdefghijklmnoX", "abcdefghijklmno"] {
            assert!(
                !webhook_secret_matches(&spec, &headers_with(presented), None),
                "near-miss {presented:?} was accepted"
            );
        }
    }
}
