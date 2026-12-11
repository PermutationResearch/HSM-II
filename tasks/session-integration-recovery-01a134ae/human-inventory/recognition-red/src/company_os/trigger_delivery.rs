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
//! `filter_spec.check` — optional proactive check (`trigger_check`): a poll/schedule delivery runs an
//! allow-listed ledger probe first and stays quiet, notifies an operator, or creates the task.
//!
//! The interval gate keys on the last *attempt* (`company_trigger_delivery_state`), not the last
//! success, so a failing or quiet subscription is retried at its interval instead of every tick.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Utc};
use company_os_core::trigger_check::CheckOutcome;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::next_task_display_number_tx;
use super::script_run::{self, InFlight, ScriptRunConfig, ScriptRunRequest};
use super::trigger_check::{self, AttemptOutcome, CheckEvaluation};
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
    /// From `company_trigger_delivery_state`; NULL until the first attempt.
    last_attempted_at: Option<DateTime<Utc>>,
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

/// Largest accepted `interval_sec`; larger or non-integer values fall back to
/// the default. `DUE_SUBSCRIPTIONS_SQL` applies the same rule, so a row the SQL
/// prefilter selects is a row this gate accepts.
const MAX_INTERVAL_SEC: u64 = 999_999_999_999;

fn interval_sec(filter_spec: &Value) -> u64 {
    filter_spec
        .get("interval_sec")
        .and_then(|v| v.as_u64())
        .filter(|v| *v <= MAX_INTERVAL_SEC)
        .unwrap_or(300)
        .max(30)
}

fn interval_due(sub: &TriggerSubRow) -> bool {
    let interval_sec = interval_sec(&sub.filter_spec.0);
    match sub.last_attempted_at.or(sub.last_delivered_at) {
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
    let watermark = sub
        .last_attempted_at
        .or(sub.last_delivered_at)
        .unwrap_or(sub.created_at);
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

/// Subscription columns plus the attempt watermark from the delivery state.
const SUBSCRIPTION_COLUMNS_SQL: &str = r#"s.id, s.company_id, s.trigger_kind, s.action_type,
                  s.action_payload, s.filter_spec, s.last_delivered_at,
                  d.last_attempted_at, s.status, s.created_at, s.last_error
           FROM company_trigger_subscriptions AS s
           LEFT JOIN company_trigger_delivery_state AS d ON d.subscription_id = s.id"#;

/// Poll/schedule subscriptions this loop can deliver (`create_task` and
/// `company_script_run`), least recently attempted first. Daemon-wake rows
/// belong to `daemon_scheduler`; selecting them here logged an
/// `unsupported_action_type` row every tick (147,632 rows locally by
/// 2026-09-30) while filling the batch so real subscriptions could starve.
/// Interval rows are prefiltered on the same rule as `interval_due`; cron rows
/// are left to `schedule_due`, which evaluates the expression.
const DUE_SUBSCRIPTIONS_SQL: &str = r#"
           WHERE s.status = 'active'
             AND s.trigger_kind IN ('poll', 'schedule')
             AND lower(btrim(s.action_type)) IN ('create_task', 'company_script_run')
             AND (
                  jsonb_typeof(s.filter_spec->'cron') = 'string'
               OR COALESCE(d.last_attempted_at, s.last_delivered_at) IS NULL
               OR COALESCE(d.last_attempted_at, s.last_delivered_at)
                  <= now() - make_interval(secs => (
                       CASE
                         WHEN jsonb_typeof(s.filter_spec->'interval_sec') = 'number'
                          AND (s.filter_spec->>'interval_sec') ~ '^[0-9]{1,12}$'
                         THEN GREATEST((s.filter_spec->>'interval_sec')::bigint, 30)
                         ELSE 300
                       END)::double precision)
             )
           ORDER BY COALESCE(d.last_attempted_at, s.last_delivered_at) ASC NULLS FIRST, s.id
           LIMIT 25"#;

async fn load_subscription(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
) -> Result<Option<TriggerSubRow>, sqlx::Error> {
    sqlx::query_as::<_, TriggerSubRow>(&format!(
        "SELECT {SUBSCRIPTION_COLUMNS_SQL} WHERE s.id = $1 AND s.company_id = $2"
    ))
    .bind(subscription_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

async fn load_subscription_by_id(
    pool: &PgPool,
    subscription_id: Uuid,
) -> Result<Option<TriggerSubRow>, sqlx::Error> {
    sqlx::query_as::<_, TriggerSubRow>(&format!(
        "SELECT {SUBSCRIPTION_COLUMNS_SQL} WHERE s.id = $1"
    ))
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

    let title = delivery_title(sub);
    let mut check: Option<CheckEvaluation> = None;
    if !ctx.force && matches!(sub.trigger_kind.as_str(), "poll" | "schedule") {
        let state = match trigger_check::load_state(pool, sub.id).await {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(
                    target: "hsm_trigger_delivery",
                    subscription_id = %sub.id,
                    %error,
                    "cannot load trigger delivery state; skipping this tick"
                );
                return TriggerDeliveryOutcome {
                    outcome: "error".into(),
                    detail: json!({ "error": error.to_string(), "code": "delivery_state_unavailable" }),
                    task_id: None,
                };
            }
        };
        match trigger_check::evaluate(pool, sub.company_id, &sub.filter_spec.0, &state).await {
            Ok(None) => {}
            Err(error) => {
                if let Err(db_error) =
                    trigger_check::record_invalid_check(pool, sub.company_id, sub.id, &error).await
                {
                    tracing::warn!(
                        target: "hsm_trigger_delivery",
                        subscription_id = %sub.id,
                        error = %db_error,
                        "cannot record invalid trigger check"
                    );
                }
                return TriggerDeliveryOutcome {
                    outcome: "skipped".into(),
                    detail: json!({ "reason": "invalid_check", "error": error.to_string() }),
                    task_id: None,
                };
            }
            Ok(Some(eval)) => match eval.decision.outcome {
                CheckOutcome::Quiet(_) => {
                    let recorded = async {
                        let mut tx = pool.begin().await?;
                        trigger_check::record_quiet_tx(&mut tx, sub.company_id, sub.id, &eval)
                            .await?;
                        tx.commit().await
                    }
                    .await;
                    if let Err(error) = recorded {
                        tracing::warn!(
                            target: "hsm_trigger_delivery",
                            subscription_id = %sub.id,
                            %error,
                            "cannot record quiet trigger check"
                        );
                    }
                    return TriggerDeliveryOutcome {
                        outcome: "quiet".into(),
                        detail: eval.summary(),
                        task_id: None,
                    };
                }
                CheckOutcome::Notify => {
                    match super::operator_notice::deliver_check_notice(
                        pool,
                        sub.company_id,
                        sub.id,
                        &title,
                        &eval,
                    )
                    .await
                    {
                        Ok(notice) => {
                            return TriggerDeliveryOutcome {
                                outcome: "notified".into(),
                                detail: json!({ "check": eval.summary(), "notice": notice }),
                                task_id: None,
                            };
                        }
                        // A notice that cannot be queued must not hide the
                        // work: fall through and create the task instead.
                        Err(error) => {
                            tracing::warn!(
                                target: "hsm_trigger_delivery",
                                subscription_id = %sub.id,
                                %error,
                                "operator notice failed; escalating to a task"
                            );
                            check = Some(eval);
                        }
                    }
                }
                CheckOutcome::Escalate => check = Some(eval),
            },
        }
    }

    let outcome = insert_task_delivery(pool, sub, &ctx, title, check.as_ref()).await;
    if outcome.outcome == "error" {
        // The previous check state is kept: the matching set was not
        // reported, so the next attempt must be able to report it.
        if let Err(error) =
            trigger_check::record_attempt(pool, sub.company_id, sub.id, AttemptOutcome::Error, None)
                .await
        {
            tracing::warn!(
                target: "hsm_trigger_delivery",
                subscription_id = %sub.id,
                %error,
                "cannot advance trigger attempt watermark after a failed delivery"
            );
        }
    }
    outcome
}

fn delivery_title(sub: &TriggerSubRow) -> String {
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
    redact_secret_text(&title)
}

async fn insert_task_delivery(
    pool: &PgPool,
    sub: &TriggerSubRow,
    ctx: &TriggerDeliveryContext,
    title: String,
    check: Option<&CheckEvaluation>,
) -> TriggerDeliveryOutcome {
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
    if let Some(check) = check {
        let summary = check.summary();
        spec.push_str("\n\n## Proactive check\n");
        spec.push_str(
            &serde_json::to_string_pretty(&summary).unwrap_or_else(|_| summary.to_string()),
        );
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
            if let Err(error) = trigger_check::record_attempt_tx(
                &mut tx,
                sub.company_id,
                sub.id,
                AttemptOutcome::Success,
                check,
            )
            .await
            {
                let msg = error.to_string();
                let _ = tx.rollback().await;
                log_delivery(
                    pool,
                    sub.company_id,
                    sub.id,
                    "error",
                    json!({ "error": msg, "code": "delivery_state_failed" }),
                )
                .await;
                return TriggerDeliveryOutcome {
                    outcome: "error".into(),
                    detail: json!({ "error": msg, "code": "delivery_state_failed" }),
                    task_id: None,
                };
            }
            // The due gates fall back to last_delivered_at when no attempt
            // watermark exists and the schedule claim compares against it, so
            // this watermark must land atomically with the task/receipt insert
            // above: a lost update here could leave the subscription "due" and
            // re-create a duplicate task on a later tick with no error surfaced.
            let watermark_res = sqlx::query(
                r#"UPDATE company_trigger_subscriptions
                   SET last_delivered_at = now(), last_error = NULL, updated_at = now()
                   WHERE id = $1"#,
            )
            .bind(sub.id)
            .execute(&mut *tx)
            .await;
            if let Err(e) = watermark_res {
                let msg = e.to_string();
                let _ = tx.rollback().await;
                log_delivery(
                    pool,
                    sub.company_id,
                    sub.id,
                    "error",
                    json!({ "error": msg, "code": "trigger_watermark_failed" }),
                )
                .await;
                return TriggerDeliveryOutcome {
                    outcome: "error".into(),
                    detail: json!({ "error": msg, "code": "trigger_watermark_failed" }),
                    task_id: None,
                };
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
    let subs = sqlx::query_as::<_, TriggerSubRow>(&format!(
        "SELECT {SUBSCRIPTION_COLUMNS_SQL} {DUE_SUBSCRIPTIONS_SQL}"
    ))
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

    // `secret` is a named sibling of the `#[serde(flatten)] event: Value`
    // field, so serde routes any top-level "secret" key into this field
    // before flattening the remainder: it can never also appear in `event`.
    let body_secret = body.secret.as_deref();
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

#[cfg(test)]
mod proactive_check_tests {
    //! Delivery-loop behaviour of `filter_spec.check` and the attempt
    //! watermark. Design: docs/plans/2026-09-30-proactive-check-and-quiet-outcome.md.
    use super::*;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn seed_create_task_sub(pool: &PgPool, company_id: Uuid, filter_spec: Value) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by)
               VALUES ($1, 'test', 'test', 'poll', 'poll', $2, 'create_task',
                       '{"title":"Proactive check"}'::jsonb, 'active', 'test')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(filter_spec))
        .fetch_one(pool)
        .await
        .expect("seed create_task subscription")
    }

    fn trigger_errors_check() -> Value {
        json!({
            "interval_sec": 30,
            "check": {
                "schema": company_os_core::trigger_check::TRIGGER_CHECK_SCHEMA_V1,
                "probe": { "kind": "ledger_count", "query": "trigger_errors" },
                "escalate_when": { "op": "gt", "value": 0 }
            }
        })
    }

    /// Make the subscription due again without waiting out its interval.
    async fn backdate_attempt(pool: &PgPool, subscription_id: Uuid) {
        sqlx::query(
            r#"UPDATE company_trigger_delivery_state
               SET last_attempted_at = last_attempted_at - interval '1 hour'
               WHERE subscription_id = $1"#,
        )
        .bind(subscription_id)
        .execute(pool)
        .await
        .expect("backdate attempt");
    }

    async fn count_for(pool: &PgPool, sql: &str, id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("count")
    }

    async fn log_count(pool: &PgPool, subscription_id: Uuid, outcome: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM company_trigger_delivery_log WHERE subscription_id = $1 AND outcome = $2",
        )
        .bind(subscription_id)
        .bind(outcome)
        .fetch_one(pool)
        .await
        .expect("log count")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn tick_never_touches_daemon_wake_rows(pool: PgPool) {
        let company_id = seed_company(&pool, "trigger-tick-daemon-rows").await;
        sqlx::query(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'cron("0 15 * * 1")',
                       'schedule', '{}'::jsonb, 'company_daemon_wake', '{}'::jsonb, 'active', 'test')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed daemon row");

        trigger_subscription_tick(&pool).await.expect("tick");
        trigger_subscription_tick(&pool).await.expect("tick");

        assert_eq!(
            count_for(
                &pool,
                "SELECT count(*) FROM company_trigger_delivery_log WHERE company_id = $1",
                company_id
            )
            .await,
            0,
            "daemon-wake rows belong to daemon_scheduler; this loop must not log them every tick"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn quiet_check_creates_nothing_and_logs_only_on_entry(pool: PgPool) {
        let company_id = seed_company(&pool, "trigger-check-quiet").await;
        let sub = seed_create_task_sub(&pool, company_id, trigger_errors_check()).await;

        trigger_subscription_tick(&pool).await.expect("first tick");
        backdate_attempt(&pool, sub).await;
        trigger_subscription_tick(&pool).await.expect("second tick");

        assert_eq!(
            count_for(
                &pool,
                "SELECT count(*) FROM tasks WHERE company_id = $1",
                company_id
            )
            .await,
            0,
            "a quiet check must not create a task"
        );
        assert_eq!(
            count_for(
                &pool,
                "SELECT count(*) FROM governance_events WHERE company_id = $1 AND actor = 'trigger_worker'",
                company_id
            )
            .await,
            0,
            "a quiet check must not write governance events"
        );
        assert_eq!(
            log_count(&pool, sub, "quiet").await,
            1,
            "one quiet row per quiet streak"
        );
        let (streak, outcome): (i64, String) = sqlx::query_as(
            "SELECT check_quiet_streak, last_attempt_outcome FROM company_trigger_delivery_state WHERE subscription_id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("state row");
        assert_eq!((streak, outcome.as_str()), (2, "quiet"));
        let delivered: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT last_delivered_at FROM company_trigger_subscriptions WHERE id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("subscription");
        assert_eq!(
            delivered, None,
            "quiet attempts must not move last_delivered_at"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn quiet_quiet_escalate_quiet_writes_two_quiet_rows_and_one_task(pool: PgPool) {
        let company_id = seed_company(&pool, "trigger-check-sequence").await;
        let sub = seed_create_task_sub(&pool, company_id, trigger_errors_check()).await;

        trigger_subscription_tick(&pool).await.expect("quiet 1");
        backdate_attempt(&pool, sub).await;
        trigger_subscription_tick(&pool).await.expect("quiet 2");

        // A delivery error logged after the last check makes the probe match.
        sqlx::query(
            "INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail) VALUES ($1, $2, 'error', '{}'::jsonb)",
        )
        .bind(company_id)
        .bind(sub)
        .execute(&pool)
        .await
        .expect("seed error row");
        backdate_attempt(&pool, sub).await;
        trigger_subscription_tick(&pool).await.expect("escalate");
        assert_eq!(
            count_for(
                &pool,
                "SELECT count(*) FROM tasks WHERE company_id = $1",
                company_id
            )
            .await,
            1,
            "a matching check escalates through the existing create_task action"
        );

        backdate_attempt(&pool, sub).await;
        trigger_subscription_tick(&pool).await.expect("quiet 3");
        assert_eq!(log_count(&pool, sub, "quiet").await, 2);
        assert_eq!(log_count(&pool, sub, "success").await, 1);
        let spec: String =
            sqlx::query_scalar("SELECT specification FROM tasks WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("task spec");
        assert!(
            spec.contains("## Proactive check"),
            "the task carries the check evidence"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invalid_check_is_logged_once_and_never_creates_tasks(pool: PgPool) {
        let company_id = seed_company(&pool, "trigger-check-invalid").await;
        let sub = seed_create_task_sub(
            &pool,
            company_id,
            json!({ "interval_sec": 30, "check": { "schema": "nope" } }),
        )
        .await;

        trigger_subscription_tick(&pool).await.expect("first tick");
        backdate_attempt(&pool, sub).await;
        trigger_subscription_tick(&pool).await.expect("second tick");

        assert_eq!(
            count_for(
                &pool,
                "SELECT count(*) FROM tasks WHERE company_id = $1",
                company_id
            )
            .await,
            0
        );
        assert_eq!(
            log_count(&pool, sub, "error").await,
            1,
            "one row per distinct error"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn attempt_watermark_holds_the_interval(pool: PgPool) {
        let company_id = seed_company(&pool, "trigger-check-interval").await;
        let sub = seed_create_task_sub(&pool, company_id, trigger_errors_check()).await;

        trigger_subscription_tick(&pool).await.expect("first tick");
        let first: DateTime<Utc> = sqlx::query_scalar(
            "SELECT check_last_checked_at FROM company_trigger_delivery_state WHERE subscription_id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("state");
        trigger_subscription_tick(&pool)
            .await
            .expect("immediate second tick");
        let second: DateTime<Utc> = sqlx::query_scalar(
            "SELECT check_last_checked_at FROM company_trigger_delivery_state WHERE subscription_id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("state");
        assert_eq!(
            first, second,
            "a subscription inside its interval is not re-checked"
        );
    }

    #[test]
    fn interval_rule_matches_the_sql_prefilter() {
        assert_eq!(interval_sec(&json!({})), 300);
        assert_eq!(interval_sec(&json!({ "interval_sec": 5 })), 30);
        assert_eq!(interval_sec(&json!({ "interval_sec": 600 })), 600);
        assert_eq!(interval_sec(&json!({ "interval_sec": 600.0 })), 300);
        assert_eq!(interval_sec(&json!({ "interval_sec": -1 })), 300);
        assert_eq!(
            interval_sec(&json!({ "interval_sec": 1_000_000_000_000u64 })),
            300
        );
        assert_eq!(
            interval_sec(&json!({ "interval_sec": 999_999_999_999u64 })),
            999_999_999_999
        );
    }
}
