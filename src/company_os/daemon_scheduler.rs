//! Background daemon scheduler — the consumer for schedule-kind daemon
//! trigger subscriptions.
//!
//! `company_daemon_install` persists rows into `company_trigger_subscriptions`
//! (connector `company_os_daemon`, action `company_daemon_wake`); this loop is
//! what makes installed daemons actually fire. Every 60 seconds it loads the
//! active schedule-kind rows, parses their cron expressions, and — when an
//! occurrence is due against the persisted `last_fired_at` watermark — invokes
//! the same internal wake logic as the manual `/work-packages/daemon/wake`
//! endpoint (`perform_daemon_wake_tx`), with actor `daemon-scheduler`.
//!
//! Design constraints:
//! - The tick itself writes NO governance events; the wake path already writes
//!   exactly one receipt per actual fire.
//! - Fail soft: a broken cron string or a failed wake is logged and skipped
//!   (the watermark still advances so a broken row cannot retry-flood every
//!   tick); the loop never dies.
//! - Restarts/downtime cannot double-fire: the watermark update commits in the
//!   same transaction as the wake, and the wake's own coalescing key (derived
//!   from the scheduled occurrence) absorbs an at-most-once race.
//! - Gate: `HSM_DAEMON_SCHEDULER=0` disables the loop (default enabled).
//! - Proactive check: a subscription with `filter_spec.check` runs an
//!   allow-listed ledger probe (`trigger_check`) before waking. A quiet
//!   occurrence advances the watermark and writes delivery state only; a notify
//!   occurrence queues one operator notice instead of a wake. The wake event
//!   carries only the stable part of the check (query and outcome) because the
//!   event is hashed into the wake's coalescing key.

use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use cron::Schedule;
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

use super::trigger_check::{self, AttemptOutcome, CheckEvaluation};
use super::work_package_api::perform_daemon_wake_tx;
use company_os_core::trigger_check::CheckOutcome;

/// Actor recorded on every scheduler-initiated wake receipt.
const SCHEDULER_ACTOR: &str = "daemon-scheduler";

const TICK_INTERVAL: Duration = Duration::from_secs(60);

fn scheduler_enabled() -> bool {
    std::env::var("HSM_DAEMON_SCHEDULER")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

/// Spawn the scheduler loop.
///
/// Supervised, unlike the raw `tokio::spawn` this replaces. That loop caught
/// its own tick errors but nothing caught the loop: a panic inside it detached
/// silently, and because the scheduler never registered with
/// [`super::worker_supervisor`] it did not appear in `/api/company/health`
/// either. Installed daemons would simply stop firing, with every health
/// surface reporting green.
///
/// The interval stays at 60s and is not wake-driven. Cron resolution is one
/// minute, so a wake could only ever save a fraction of a period the schedule
/// itself does not distinguish — the wake exists for [`WAKE`], which covers a
/// daemon installed with an occurrence already due.
pub fn start_daemon_scheduler(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !scheduler_enabled() {
        tracing::info!(
            target: "hsm_daemon_scheduler",
            "daemon scheduler disabled via HSM_DAEMON_SCHEDULER=0"
        );
        return None;
    }
    const NAME: &str = super::work_wake::DAEMON_SCHEDULER.worker();
    Some(super::worker_supervisor::spawn_supervised_loop(
        NAME,
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match daemon_scheduler_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat(NAME),
                        Err(e) => {
                            super::worker_supervisor::tick_failed(
                                NAME,
                                "daemon_scheduler_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm_daemon_scheduler",
                                "scheduler tick failed: {e}"
                            );
                        }
                    }
                    super::worker_supervisor::wait_for_work(NAME, TICK_INTERVAL).await;
                }
            }
        },
    ))
}

/// Extract a cron expression from a daemon trigger text such as
/// `cron("0 15 * * 1")`, `cron(0 15 * * 1)`, or a bare `0 15 * * 1`, and
/// normalize it to the 6/7-field form the `cron` crate parses (a standard
/// 5-field expression gets `0` seconds prepended). Returns `None` when the
/// text is not cron-shaped.
pub(crate) fn extract_cron_expr(trigger_text: &str) -> Option<String> {
    let t = trigger_text.trim();
    let inner = if let Some(start) = t.find("cron(") {
        let rest = &t[start + "cron(".len()..];
        let end = rest.find(')')?;
        rest[..end]
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim()
    } else {
        t
    };
    let fields: Vec<&str> = inner.split_whitespace().collect();
    let candidate = match fields.len() {
        5 => format!("0 {}", fields.join(" ")),
        6 | 7 => fields.join(" "),
        _ => return None,
    };
    // Field count alone is not enough — prose like "A file arrives in the
    // inbox." has 6 words. Only a candidate the cron parser accepts is cron.
    Schedule::from_str(&candidate).ok().map(|_| candidate)
}

/// The single occurrence that makes a subscription due right now, if any: the
/// first cron occurrence strictly after the watermark that is not in the
/// future. Missed occurrences during downtime collapse into one fire (the
/// watermark then jumps past them).
pub(crate) fn due_occurrence(
    schedule: &Schedule,
    watermark: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    schedule
        .after(&watermark)
        .next()
        .filter(|next| *next <= now)
}

#[derive(sqlx::FromRow)]
struct ScheduledSubRow {
    id: Uuid,
    company_id: Uuid,
    filter_spec: SqlxJson<Value>,
    last_fired_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    created_at: DateTime<Utc>,
}

/// One scheduler pass: fire every due schedule-kind daemon subscription.
/// Never returns Err for a single bad row — only for a failure to load the
/// candidate set at all.
pub async fn daemon_scheduler_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    // A single streaming SELECT gives this tick a stable candidate snapshot
    // without the old hard first-page cutoff. That keeps memory bounded by the
    // SQLx stream while guaranteeing newer rows cannot be starved forever by
    // 200 older, not-due subscriptions.
    let mut subs = sqlx::query_as::<_, ScheduledSubRow>(
        r#"SELECT id, company_id, filter_spec, last_fired_at, last_error, created_at
           FROM company_trigger_subscriptions
           WHERE status = 'active'
             AND trigger_kind = 'schedule'
             AND connector_key = 'company_os_daemon'
             AND action_type = 'company_daemon_wake'
           ORDER BY updated_at ASC, id ASC"#,
    )
    .fetch(pool);

    let now = Utc::now();
    while let Some(sub) = subs.try_next().await? {
        fire_subscription_if_due(pool, &sub, now).await;
    }
    Ok(())
}

enum CheckStep {
    /// The occurrence was handled without a wake (quiet, notified, invalid
    /// check, or state unavailable).
    Handled,
    /// Wake as before; `Some` carries the escalating check for the receipt.
    Wake(Option<Box<CheckEvaluation>>),
}

async fn advance_quiet_watermark(
    pool: &PgPool,
    sub: &ScheduledSubRow,
    eval: Option<&CheckEvaluation>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    if let Some(eval) = eval {
        trigger_check::record_quiet_tx(&mut tx, sub.company_id, sub.id, eval).await?;
    }
    sqlx::query(
        r#"UPDATE company_trigger_subscriptions
           SET last_fired_at = now(), last_error = NULL, updated_at = now()
           WHERE id = $1"#,
    )
    .bind(sub.id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Evaluate the subscription's optional proactive check for a due occurrence.
async fn run_check(
    pool: &PgPool,
    sub: &ScheduledSubRow,
    spec: &Value,
    daemon_content: &str,
) -> CheckStep {
    let state = match trigger_check::load_state(pool, sub.id).await {
        Ok(state) => state,
        Err(error) => {
            // Transient: leave the watermark so the next tick retries.
            tracing::warn!(
                target: "hsm_daemon_scheduler",
                subscription_id = %sub.id,
                %error,
                "cannot load trigger delivery state; retrying next tick"
            );
            return CheckStep::Handled;
        }
    };
    let eval = match trigger_check::evaluate(pool, sub.company_id, spec, &state).await {
        Ok(None) => return CheckStep::Wake(None),
        Ok(Some(eval)) => eval,
        Err(error) => {
            record_failure_watermark(pool, sub.id, &format!("invalid trigger check: {error}"))
                .await;
            return CheckStep::Handled;
        }
    };
    match eval.decision.outcome {
        CheckOutcome::Escalate => CheckStep::Wake(Some(Box::new(eval))),
        CheckOutcome::Quiet(_) => {
            if let Err(error) = advance_quiet_watermark(pool, sub, Some(&eval)).await {
                tracing::warn!(
                    target: "hsm_daemon_scheduler",
                    subscription_id = %sub.id,
                    %error,
                    "cannot record quiet occurrence; retrying next tick"
                );
            }
            CheckStep::Handled
        }
        CheckOutcome::Notify => {
            let headline = daemon_headline(daemon_content);
            match super::operator_notice::deliver_check_notice(
                pool,
                sub.company_id,
                sub.id,
                &headline,
                &eval,
            )
            .await
            {
                Ok(_) => {
                    if let Err(error) = advance_quiet_watermark(pool, sub, None).await {
                        tracing::warn!(
                            target: "hsm_daemon_scheduler",
                            subscription_id = %sub.id,
                            %error,
                            "notice queued but watermark not advanced"
                        );
                    }
                    CheckStep::Handled
                }
                // A notice that cannot be queued must not hide the work.
                Err(error) => {
                    tracing::warn!(
                        target: "hsm_daemon_scheduler",
                        subscription_id = %sub.id,
                        %error,
                        "operator notice failed; waking the daemon instead"
                    );
                    CheckStep::Wake(Some(Box::new(eval)))
                }
            }
        }
    }
}

/// First non-empty body line of DAEMON.md (heading marks stripped), skipping
/// the YAML frontmatter block, for operator notices.
fn daemon_headline(content: &str) -> String {
    let mut lines = content.lines().peekable();
    if lines.peek().map(|line| line.trim()) == Some("---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    lines
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .unwrap_or("Scheduled daemon check")
        .chars()
        .take(160)
        .collect()
}

/// Advance the watermark outside the wake transaction — used on failed fires
/// so a permanently broken wake cannot retry-flood every tick; it will only be
/// attempted again at the next cron occurrence.
async fn advance_watermark_with_error(
    pool: &PgPool,
    subscription_id: Uuid,
    error: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE company_trigger_subscriptions
           SET last_fired_at = now(), last_error = $2, updated_at = now()
           WHERE id = $1"#,
    )
    .bind(subscription_id)
    .bind(error)
    .execute(pool)
    .await
    .map(|_| ())
}

async fn record_failure_watermark(pool: &PgPool, subscription_id: Uuid, error: &str) {
    if let Err(db_error) = advance_watermark_with_error(pool, subscription_id, error).await {
        tracing::error!(
            target: "hsm_daemon_scheduler",
            %subscription_id,
            error = %db_error,
            failure = error,
            "failed to persist scheduler failure watermark; subscription remains retryable"
        );
    }
}

async fn fire_subscription_if_due(pool: &PgPool, sub: &ScheduledSubRow, now: DateTime<Utc>) {
    let spec = &sub.filter_spec.0;
    let trigger_text = spec
        .get("trigger")
        .and_then(|t| t.get("trigger"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let Some(expr) = extract_cron_expr(trigger_text) else {
        let msg = format!(
            "invalid or non-cron schedule trigger: {}",
            if trigger_text.is_empty() {
                "<missing>"
            } else {
                trigger_text
            }
        );
        // A malformed expression has no occurrence against which the normal
        // watermark gate can compare. Persist the diagnostic once, then leave
        // an unchanged row alone. Editing the trigger changes this fingerprint
        // and makes it eligible for validation again immediately.
        if sub.last_error.as_deref() == Some(msg.as_str()) {
            return;
        }
        tracing::warn!(
            target: "hsm_daemon_scheduler",
            subscription_id = %sub.id,
            trigger = trigger_text,
            "{msg}"
        );
        record_failure_watermark(pool, sub.id, &msg).await;
        return;
    };
    let schedule = match Schedule::from_str(&expr) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(
                target: "hsm_daemon_scheduler",
                subscription_id = %sub.id,
                cron = %expr,
                error = %e,
                "invalid cron expression; skipping"
            );
            record_failure_watermark(pool, sub.id, &format!("invalid cron expression: {e}")).await;
            return;
        }
    };

    let watermark = sub.last_fired_at.unwrap_or(sub.created_at);
    let Some(scheduled_for) = due_occurrence(&schedule, watermark, now) else {
        return;
    };

    let Some(content) = spec.get("daemon_content").and_then(Value::as_str) else {
        // Subscriptions installed before daemon_content was persisted cannot be
        // woken without the DAEMON.md; reinstalling the daemon repairs them.
        tracing::debug!(
            target: "hsm_daemon_scheduler",
            subscription_id = %sub.id,
            "due schedule subscription has no daemon_content; reinstall the daemon to enable scheduled fires"
        );
        record_failure_watermark(
            pool,
            sub.id,
            "due schedule subscription has no daemon_content; reinstall daemon",
        )
        .await;
        return;
    };
    let check = match run_check(pool, sub, spec, content).await {
        CheckStep::Handled => return,
        CheckStep::Wake(check) => check,
    };
    let source = spec
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("daemon-scheduler");
    // The scheduled occurrence is part of the event, so the wake's coalescing
    // key is stable for this occurrence: a racing duplicate fire coalesces
    // onto the open run instead of creating a second task/bead.
    let mut event = json!({
        "kind": "schedule",
        "subscription_id": sub.id,
        "cron": expr,
        "scheduled_for": scheduled_for.to_rfc3339(),
    });
    if let Some(check) = check.as_deref() {
        event["check"] = json!({
            "query": check.spec.query.name(),
            "outcome": "escalate",
        });
    }
    let auth = json!({ "auth_mode": "daemon_scheduler_internal" });

    let tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            tracing::warn!(
                target: "hsm_daemon_scheduler",
                subscription_id = %sub.id,
                error = %e,
                "cannot begin wake transaction"
            );
            return;
        }
    };
    match perform_daemon_wake_tx(
        tx,
        sub.company_id,
        SCHEDULER_ACTOR,
        &auth,
        content,
        source,
        event,
        true,
    )
    .await
    {
        Ok((mut tx, outcome)) => {
            // Watermark commits atomically with the wake: a crash between the
            // two cannot record a fire that never persisted (or vice versa).
            let update = sqlx::query(
                r#"UPDATE company_trigger_subscriptions
                   SET last_fired_at = now(), last_error = NULL, updated_at = now()
                   WHERE id = $1"#,
            )
            .bind(sub.id)
            .execute(&mut *tx)
            .await;
            if let Err(e) = update {
                tracing::warn!(
                    target: "hsm_daemon_scheduler",
                    subscription_id = %sub.id,
                    error = %e,
                    "watermark update failed; rolling back wake"
                );
                return;
            }
            if let Some(check) = check.as_deref() {
                if let Err(e) = trigger_check::record_attempt_tx(
                    &mut tx,
                    sub.company_id,
                    sub.id,
                    AttemptOutcome::Success,
                    Some(check),
                )
                .await
                {
                    tracing::warn!(
                        target: "hsm_daemon_scheduler",
                        subscription_id = %sub.id,
                        error = %e,
                        "check state update failed; rolling back wake"
                    );
                    return;
                }
            }
            match tx.commit().await {
                Ok(()) => tracing::info!(
                    target: "hsm_daemon_scheduler",
                    subscription_id = %sub.id,
                    company_id = %sub.company_id,
                    daemon_id = %outcome.daemon_id,
                    scheduled_for = %scheduled_for,
                    coalesced = outcome.coalesced,
                    task_id = ?outcome.task_id,
                    "scheduled daemon wake fired"
                ),
                Err(e) => tracing::warn!(
                    target: "hsm_daemon_scheduler",
                    subscription_id = %sub.id,
                    error = %e,
                    "wake commit failed"
                ),
            }
        }
        Err((status, body)) => {
            let msg = format!("scheduler wake failed ({status}): {}", body.0);
            tracing::warn!(
                target: "hsm_daemon_scheduler",
                subscription_id = %sub.id,
                company_id = %sub.company_id,
                scheduled_for = %scheduled_for,
                "{msg}"
            );
            record_failure_watermark(pool, sub.id, &msg).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn tick_fires_due_schedule_subscription_exactly_once(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('daemon-scheduler-tick', 'Daemon Scheduler Tick') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        // The real sample daemon: the wake path must parse actual DAEMON.md content.
        let content = std::fs::read_to_string(".agents/daemons/company-os-docs-drift/DAEMON.md")
            .expect("sample DAEMON.md (test runs from repo root)");
        // Same row shape the daemon install writes, backdated so one weekly
        // occurrence is overdue.
        sqlx::query(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, created_at)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'company-os-docs-drift',
                       'cron("0 15 * * 1")', 'schedule', $2, 'company_daemon_wake', '{}'::jsonb,
                       'active', 'test', now() - interval '30 days')"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "daemon_id": "company-os-docs-drift",
            "source": "test-install",
            "trigger": { "trigger": "cron(\"0 15 * * 1\")", "trigger_kind": "schedule" },
            "daemon_content": content,
        })))
        .execute(&pool)
        .await
        .expect("seed schedule subscription");

        daemon_scheduler_tick(&pool).await.expect("first tick");

        let fired: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT last_fired_at FROM company_trigger_subscriptions WHERE company_id = $1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("subscription row");
        assert!(fired.is_some(), "watermark must advance on a fire");
        let tasks_after_first: i64 =
            sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("task count");
        assert!(
            tasks_after_first >= 1,
            "a scheduled fire must create a wake task"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id = $1 AND actor = $2",
        )
        .bind(company_id)
        .bind(SCHEDULER_ACTOR)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert!(
            receipts >= 1,
            "the fire must leave a governance receipt attributed to the scheduler"
        );

        // The overdue occurrence is consumed: a second tick must not re-fire.
        daemon_scheduler_tick(&pool).await.expect("second tick");
        let tasks_after_second: i64 =
            sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("task count");
        assert_eq!(
            tasks_after_first, tasks_after_second,
            "a consumed occurrence must not fire again until the next cron occurrence"
        );
    }

    #[test]
    fn extracts_cron_from_daemon_trigger_texts() {
        assert_eq!(
            extract_cron_expr(r#"cron("0 15 * * 1")"#).as_deref(),
            Some("0 0 15 * * 1")
        );
        assert_eq!(
            extract_cron_expr("cron(0 15 * * 1)").as_deref(),
            Some("0 0 15 * * 1")
        );
        assert_eq!(
            extract_cron_expr("cron('30 2 * * *')").as_deref(),
            Some("0 30 2 * * *")
        );
        // Already 6-field (with seconds) passes through unchanged.
        assert_eq!(
            extract_cron_expr("cron(0 0 12 * * *)").as_deref(),
            Some("0 0 12 * * *")
        );
        assert_eq!(
            extract_cron_expr("15 10 * * MON").as_deref(),
            Some("0 15 10 * * MON")
        );
        assert_eq!(extract_cron_expr("A file arrives in the inbox."), None);
        assert_eq!(extract_cron_expr("cron()"), None);
    }

    #[test]
    fn normalized_expressions_parse_and_compute_due_ness() {
        let expr = extract_cron_expr(r#"cron("0 12 * * *")"#).unwrap();
        let schedule = Schedule::from_str(&expr).expect("normalized cron parses");

        let watermark = "2026-07-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        // One second before the first occurrence: not due.
        let before = "2026-07-01T11:59:59Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(due_occurrence(&schedule, watermark, before), None);
        // After it: due exactly at the occurrence.
        let after = "2026-07-02T09:00:00Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(
            due_occurrence(&schedule, watermark, after),
            Some("2026-07-01T12:00:00Z".parse::<DateTime<Utc>>().unwrap())
        );
        // Watermark advanced past the occurrence: no longer due.
        let advanced = "2026-07-01T12:00:01Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(due_occurrence(&schedule, advanced, after), None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn watermark_database_failure_is_not_reported_as_success(pool: PgPool) {
        sqlx::query("DROP TABLE company_trigger_subscriptions CASCADE")
            .execute(&pool)
            .await
            .expect("remove watermark table");

        let result =
            advance_watermark_with_error(&pool, Uuid::new_v4(), "expected watermark failure").await;
        assert!(
            result.is_err(),
            "watermark persistence failure must propagate"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn malformed_schedule_advances_watermark_and_records_error(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('daemon-malformed', 'Daemon Malformed') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let sub_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, created_at)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'broken', 'broken',
                       'schedule', $2, 'company_daemon_wake', '{}'::jsonb, 'active', 'test',
                       now() - interval '1 day') RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({ "trigger": { "trigger": "not a cron" } })))
        .fetch_one(&pool)
        .await
        .expect("seed malformed subscription");

        daemon_scheduler_tick(&pool).await.expect("tick");

        let (watermark, last_error): (Option<DateTime<Utc>>, Option<String>) = sqlx::query_as(
            "SELECT last_fired_at, last_error FROM company_trigger_subscriptions WHERE id=$1",
        )
        .bind(sub_id)
        .fetch_one(&pool)
        .await
        .expect("load subscription");
        assert!(
            watermark.is_some(),
            "malformed rows must advance their watermark"
        );
        assert!(last_error.as_deref().unwrap_or("").contains("cron"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn malformed_schedule_is_not_rewritten_on_immediate_second_tick(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('daemon-malformed-stable', 'Daemon Malformed Stable') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let sub_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, created_at)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'broken-stable', 'broken',
                       'schedule', $2, 'company_daemon_wake', '{}'::jsonb, 'active', 'test',
                       now() - interval '1 day') RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(
            json!({ "trigger": { "trigger": "still not cron" } }),
        ))
        .fetch_one(&pool)
        .await
        .expect("seed malformed subscription");

        daemon_scheduler_tick(&pool).await.expect("first tick");
        let first: (Option<DateTime<Utc>>, DateTime<Utc>, Option<String>) = sqlx::query_as(
            "SELECT last_fired_at, updated_at, last_error FROM company_trigger_subscriptions WHERE id=$1",
        )
        .bind(sub_id)
        .fetch_one(&pool)
        .await
        .expect("first observation");

        daemon_scheduler_tick(&pool).await.expect("second tick");
        let second: (Option<DateTime<Utc>>, DateTime<Utc>, Option<String>) = sqlx::query_as(
            "SELECT last_fired_at, updated_at, last_error FROM company_trigger_subscriptions WHERE id=$1",
        )
        .bind(sub_id)
        .fetch_one(&pool)
        .await
        .expect("second observation");

        assert_eq!(second, first, "unchanged malformed rows must not churn");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn due_schedule_without_daemon_content_advances_with_error(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('daemon-missing-content', 'Daemon Missing Content') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let sub_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, created_at,
                last_fired_at)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'missing-content',
                       'cron("* * * * *")', 'schedule', $2, 'company_daemon_wake', '{}'::jsonb,
                       'active', 'test', now() - interval '1 day', now() - interval '2 minutes')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "trigger": { "trigger": "cron(\"* * * * *\")" },
            "source": "legacy-install"
        })))
        .fetch_one(&pool)
        .await
        .expect("seed missing-content subscription");

        daemon_scheduler_tick(&pool).await.expect("tick");

        let (watermark, last_error): (Option<DateTime<Utc>>, Option<String>) = sqlx::query_as(
            "SELECT last_fired_at, last_error FROM company_trigger_subscriptions WHERE id=$1",
        )
        .bind(sub_id)
        .fetch_one(&pool)
        .await
        .expect("load subscription");
        assert!(watermark.unwrap() > Utc::now() - chrono::Duration::seconds(30));
        assert!(last_error
            .as_deref()
            .unwrap_or("")
            .contains("daemon_content"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn tick_does_not_starve_candidates_after_first_two_hundred(pool: PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('daemon-no-starvation', 'Daemon No Starvation') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, last_fired_at, updated_at)
               SELECT $1, 'company_os_daemon', 'authored_work_package', 'old-' || n::text,
                      'cron("0 0 1 1 *")', 'schedule',
                      jsonb_build_object('trigger', jsonb_build_object('trigger', 'cron("0 0 1 1 *")')),
                      'company_daemon_wake', '{}'::jsonb, 'active', 'test', now(),
                      now() - interval '2 days'
               FROM generate_series(1, 200) n"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed first page");
        let tail_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, updated_at)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'tail', 'broken',
                       'schedule', $2, 'company_daemon_wake', '{}'::jsonb, 'active', 'test', now())
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({ "trigger": { "trigger": "not a cron" } })))
        .fetch_one(&pool)
        .await
        .expect("seed tail candidate");

        daemon_scheduler_tick(&pool).await.expect("tick");

        let last_error: Option<String> =
            sqlx::query_scalar("SELECT last_error FROM company_trigger_subscriptions WHERE id=$1")
                .bind(tail_id)
                .fetch_one(&pool)
                .await
                .expect("load tail");
        assert!(last_error.is_some(), "the 201st candidate must be examined");
    }
}

#[cfg(test)]
mod proactive_check_tests {
    //! Daemon-scheduler behaviour of `filter_spec.check`.
    use super::*;

    async fn seed_daemon_sub(pool: &PgPool, slug: &str, check: Value) -> (Uuid, Uuid) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let content = std::fs::read_to_string(".agents/daemons/company-os-docs-drift/DAEMON.md")
            .expect("sample DAEMON.md (test runs from repo root)");
        let sub = sqlx::query_scalar::<_, Uuid>(
            r#"INSERT INTO company_trigger_subscriptions
               (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
                filter_spec, action_type, action_payload, status, created_by, created_at)
               VALUES ($1, 'company_os_daemon', 'authored_work_package', 'company-os-docs-drift',
                       'cron("0 15 * * 1")', 'schedule', $2, 'company_daemon_wake', '{}'::jsonb,
                       'active', 'test', now() - interval '30 days')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "daemon_id": "company-os-docs-drift",
            "source": "test-install",
            "trigger": { "trigger": "cron(\"0 15 * * 1\")", "trigger_kind": "schedule" },
            "daemon_content": content,
            "check": check,
        })))
        .fetch_one(pool)
        .await
        .expect("seed schedule subscription");
        (company_id, sub)
    }

    fn check(query: &str, op: &str, value: i64) -> Value {
        json!({
            "schema": company_os_core::trigger_check::TRIGGER_CHECK_SCHEMA_V1,
            "probe": { "kind": "ledger_count", "query": query },
            "escalate_when": { "op": op, "value": value }
        })
    }

    async fn task_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id = $1")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .expect("task count")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn quiet_occurrence_advances_watermark_without_a_wake(pool: PgPool) {
        let (company_id, sub) = seed_daemon_sub(
            &pool,
            "daemon-check-quiet",
            check("trigger_errors", "gt", 0),
        )
        .await;

        daemon_scheduler_tick(&pool).await.expect("first tick");
        daemon_scheduler_tick(&pool).await.expect("second tick");

        assert_eq!(
            task_count(&pool, company_id).await,
            0,
            "quiet must not wake"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id = $1 AND actor = $2",
        )
        .bind(company_id)
        .bind(SCHEDULER_ACTOR)
        .fetch_one(&pool)
        .await
        .expect("receipt count");
        assert_eq!(receipts, 0, "quiet occurrences write no governance receipt");
        let fired: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT last_fired_at FROM company_trigger_subscriptions WHERE id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("subscription");
        assert!(
            fired.is_some(),
            "a quiet occurrence is a handled occurrence"
        );
        let quiet_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_trigger_delivery_log WHERE subscription_id = $1 AND outcome = 'quiet'",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("log count");
        assert_eq!(quiet_rows, 1, "the consumed occurrence is checked once");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn escalating_check_wakes_and_records_state(pool: PgPool) {
        // `gte 0` always holds, so the check escalates.
        let (company_id, sub) = seed_daemon_sub(
            &pool,
            "daemon-check-escalate",
            check("trigger_errors", "gte", 0),
        )
        .await;

        daemon_scheduler_tick(&pool).await.expect("tick");

        assert!(
            task_count(&pool, company_id).await >= 1,
            "escalation wakes the daemon"
        );
        let (attempt, outcome): (String, Option<String>) = sqlx::query_as(
            "SELECT last_attempt_outcome, check_last_outcome FROM company_trigger_delivery_state WHERE subscription_id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("state row");
        assert_eq!(attempt, "success");
        assert_eq!(outcome.as_deref(), Some("escalate"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invalid_check_advances_watermark_and_never_wakes(pool: PgPool) {
        let (company_id, sub) =
            seed_daemon_sub(&pool, "daemon-check-invalid", json!({ "schema": "nope" })).await;

        daemon_scheduler_tick(&pool).await.expect("tick");

        assert_eq!(task_count(&pool, company_id).await, 0);
        let last_error: Option<String> = sqlx::query_scalar(
            "SELECT last_error FROM company_trigger_subscriptions WHERE id = $1",
        )
        .bind(sub)
        .fetch_one(&pool)
        .await
        .expect("subscription");
        assert!(
            last_error.is_some_and(|e| e.starts_with("invalid trigger check")),
            "the invalid check is surfaced on the subscription"
        );
    }

    #[test]
    fn daemon_headline_skips_frontmatter_fences() {
        assert_eq!(
            daemon_headline("---\nid: x\n---\n# Docs drift\nbody"),
            "Docs drift"
        );
        assert_eq!(
            daemon_headline("---\nid: x\n---\n"),
            "Scheduled daemon check"
        );
        assert_eq!(daemon_headline("\n\n## Weekly review\n"), "Weekly review");
        assert_eq!(daemon_headline(""), "Scheduled daemon check");
    }
}
