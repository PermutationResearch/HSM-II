//! Effects for proactive trigger checks, plus the per-subscription delivery
//! state both trigger loops share.
//!
//! The decision rules live in `company_os_core::trigger_check` and are tested
//! there without a database. This module owns what they deliberately do not:
//! the allow-listed probe SQL, the `company_trigger_delivery_state` row (the
//! attempt watermark and check state), and the one delivery-log row written
//! when a subscription enters a quiet streak.
//!
//! Design: `docs/plans/2026-09-30-proactive-check-and-quiet-outcome.md`.
//!
//! Callers:
//! - `trigger_delivery` (poll/schedule `create_task` subscriptions);
//! - `daemon_scheduler` (cron `company_daemon_wake` subscriptions).
//!
//! Receipt policy: a quiet occurrence writes the state row only, plus one
//! delivery-log row when the subscription *enters* quiet. It writes no
//! governance event. A per-tick write is what flooded memory with 182k
//! dream-snapshot rows and the delivery log with 147k `skipped` rows.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use company_os_core::trigger_check::{
    decide, fingerprint_ids, CheckDecision, CheckOutcome, CheckState, LedgerQuery, OutcomeKind,
    ProbeResult, TriggerCheckError, TriggerCheckSpec,
};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Matching ids fingerprinted per probe. A larger set saturates the count at
/// `MAX_PROBE_IDS + 1` and fingerprints the first `MAX_PROBE_IDS` by id.
const MAX_PROBE_IDS: i64 = 10_000;
/// "Since the previous check" queries look back this far on a first check.
const FIRST_CHECK_LOOKBACK_HOURS: i64 = 24;

/// What one delivery attempt ended as; stored as
/// `company_trigger_delivery_state.last_attempt_outcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttemptOutcome {
    Success,
    Error,
    Quiet,
    Notified,
    InvalidCheck,
}

impl AttemptOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Error => "error",
            Self::Quiet => "quiet",
            Self::Notified => "notified",
            Self::InvalidCheck => "invalid_check",
        }
    }
}

/// The persisted check state of one subscription. The attempt watermark in
/// the same row is read by the delivery tick's SQL, not through this struct.
#[derive(Clone, Debug, Default)]
pub(crate) struct DeliveryState {
    pub check: CheckState,
    pub check_last_checked_at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct DeliveryStateRow {
    check_last_outcome: Option<String>,
    check_reported_fingerprint: Option<String>,
    check_last_count: Option<i64>,
    check_last_probe_error: Option<String>,
    check_quiet_streak: i64,
    check_last_checked_at: Option<DateTime<Utc>>,
    check_last_notified_at: Option<DateTime<Utc>>,
}

pub(crate) async fn load_state(
    pool: &PgPool,
    subscription_id: Uuid,
) -> Result<DeliveryState, sqlx::Error> {
    let row = sqlx::query_as::<_, DeliveryStateRow>(
        r#"SELECT check_last_outcome, check_reported_fingerprint,
                  check_last_count, check_last_probe_error, check_quiet_streak,
                  check_last_checked_at, check_last_notified_at
           FROM company_trigger_delivery_state
           WHERE subscription_id = $1"#,
    )
    .bind(subscription_id)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(|row| DeliveryState {
            check: CheckState {
                last_outcome: row.check_last_outcome.as_deref().and_then(OutcomeKind::parse),
                reported_fingerprint: row.check_reported_fingerprint,
                last_count: row.check_last_count,
                last_probe_error: row.check_last_probe_error,
                last_notified_at: row.check_last_notified_at.map(|at| at.timestamp()),
                quiet_streak: row.check_quiet_streak,
            },
            check_last_checked_at: row.check_last_checked_at,
        })
        .unwrap_or_default())
}

/// One evaluated check: the parsed spec, what the probe saw, and the decision.
#[derive(Clone, Debug)]
pub(crate) struct CheckEvaluation {
    pub spec: TriggerCheckSpec,
    pub probe: Option<ProbeResult>,
    pub decision: CheckDecision,
    pub checked_at: DateTime<Utc>,
}

impl CheckEvaluation {
    pub fn quiet_reason(&self) -> Option<&'static str> {
        match self.decision.outcome {
            CheckOutcome::Quiet(reason) => Some(reason.as_str()),
            _ => None,
        }
    }

    /// Compact evidence for task specifications, wake events and log rows.
    pub fn summary(&self) -> Value {
        json!({
            "schema": company_os_core::trigger_check::TRIGGER_CHECK_SCHEMA_V1,
            "query": self.spec.query.name(),
            "outcome": self.decision.outcome.kind().as_str(),
            "quiet_reason": self.quiet_reason(),
            "count": self.probe.as_ref().map(|p| p.count),
            "fingerprint": self.probe.as_ref().map(|p| p.fingerprint.as_str()),
            "probe_error": self.decision.probe_error,
            "quiet_streak": self.decision.next_state.quiet_streak,
            "checked_at": self.checked_at.to_rfc3339(),
        })
    }
}

/// Parse and evaluate a subscription's `filter_spec.check`.
///
/// `Ok(None)`: no check configured, so the caller keeps its existing
/// behaviour. `Err`: the check block is invalid; the caller must not escalate
/// on every tick because of it (see `record_attempt`).
pub(crate) async fn evaluate(
    pool: &PgPool,
    company_id: Uuid,
    filter_spec: &Value,
    state: &DeliveryState,
) -> Result<Option<CheckEvaluation>, TriggerCheckError> {
    let Some(spec) = TriggerCheckSpec::from_filter_spec(filter_spec)? else {
        return Ok(None);
    };
    let checked_at = Utc::now();
    let since = state
        .check_last_checked_at
        .unwrap_or_else(|| checked_at - ChronoDuration::hours(FIRST_CHECK_LOOKBACK_HOURS));
    let probe = run_probe(pool, company_id, &spec.query, since).await;
    let decision = match &probe {
        Ok(result) => decide(&spec, Ok(result), &state.check, checked_at.timestamp()),
        Err(error) => decide(&spec, Err(error.as_str()), &state.check, checked_at.timestamp()),
    };
    Ok(Some(CheckEvaluation {
        spec,
        probe: probe.ok(),
        decision,
        checked_at,
    }))
}

/// Run one allow-listed probe in its own read-only tenant transaction, so a
/// failing probe cannot poison the caller's write transaction.
async fn run_probe(
    pool: &PgPool,
    company_id: Uuid,
    query: &LedgerQuery,
    since: DateTime<Utc>,
) -> Result<ProbeResult, String> {
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| format!("probe transaction: {e}"))?;
    let limit = MAX_PROBE_IDS + 1;
    let ids: Vec<String> = match query {
        LedgerQuery::TasksOverdue { older_than_hours } => {
            sqlx::query_scalar(
                r#"SELECT id::text FROM tasks
                   WHERE company_id = $1
                     AND state NOT IN ('done', 'cancelled')
                     AND due_at IS NOT NULL
                     AND due_at < now() - make_interval(hours => $2)
                   ORDER BY id
                   LIMIT $3"#,
            )
            .bind(company_id)
            .bind(*older_than_hours as i32)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
        }
        LedgerQuery::TasksInState { states } => {
            sqlx::query_scalar(
                r#"SELECT id::text FROM tasks
                   WHERE company_id = $1 AND state = ANY($2::text[])
                   ORDER BY id
                   LIMIT $3"#,
            )
            .bind(company_id)
            .bind(states)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
        }
        LedgerQuery::ApprovalsPending { older_than_hours } => {
            sqlx::query_scalar(
                r#"SELECT id::text FROM company_approval_requests
                   WHERE company_id = $1
                     AND status = 'pending'
                     AND created_at < now() - make_interval(hours => $2)
                   ORDER BY id
                   LIMIT $3"#,
            )
            .bind(company_id)
            .bind(*older_than_hours as i32)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
        }
        LedgerQuery::TriggerErrors => {
            sqlx::query_scalar(
                r#"SELECT id::text FROM company_trigger_delivery_log
                   WHERE company_id = $1 AND outcome = 'error' AND created_at > $2
                   ORDER BY id
                   LIMIT $3"#,
            )
            .bind(company_id)
            .bind(since)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
        }
        LedgerQuery::MemoryEntriesSince => {
            sqlx::query_scalar(
                r#"SELECT id::text FROM company_memory_entries
                   WHERE company_id = $1 AND created_at > $2
                   ORDER BY id
                   LIMIT $3"#,
            )
            .bind(company_id)
            .bind(since)
            .bind(limit)
            .fetch_all(&mut *tx)
            .await
        }
    }
    .map_err(|e| format!("{} probe failed: {e}", query.name()))?;
    let _ = tx.rollback().await;
    Ok(ProbeResult {
        count: ids.len() as i64,
        fingerprint: fingerprint_ids(ids.iter().take(MAX_PROBE_IDS as usize)),
    })
}

/// Record one delivery attempt in the caller's transaction. With `check`, the
/// check state is replaced by the evaluation's next state; without it the
/// check columns are left as they are.
pub(crate) async fn record_attempt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    subscription_id: Uuid,
    outcome: AttemptOutcome,
    check: Option<&CheckEvaluation>,
) -> Result<(), sqlx::Error> {
    match check {
        None => {
            sqlx::query(
                r#"INSERT INTO company_trigger_delivery_state
                       (subscription_id, company_id, last_attempted_at, last_attempt_outcome, updated_at)
                   VALUES ($1, $2, now(), $3, now())
                   ON CONFLICT (subscription_id) DO UPDATE
                   SET last_attempted_at = now(),
                       last_attempt_outcome = EXCLUDED.last_attempt_outcome,
                       updated_at = now()"#,
            )
            .bind(subscription_id)
            .bind(company_id)
            .bind(outcome.as_str())
            .execute(&mut **tx)
            .await?;
        }
        Some(eval) => {
            let next = &eval.decision.next_state;
            sqlx::query(
                r#"INSERT INTO company_trigger_delivery_state
                       (subscription_id, company_id, last_attempted_at, last_attempt_outcome,
                        check_last_outcome, check_quiet_reason, check_reported_fingerprint,
                        check_last_count, check_last_probe_error, check_quiet_streak,
                        check_last_checked_at, check_last_notified_at, updated_at)
                   VALUES ($1, $2, now(), $3, $4, $5, $6, $7, $8, $9, $10, $11, now())
                   ON CONFLICT (subscription_id) DO UPDATE
                   SET last_attempted_at = now(),
                       last_attempt_outcome = EXCLUDED.last_attempt_outcome,
                       check_last_outcome = EXCLUDED.check_last_outcome,
                       check_quiet_reason = EXCLUDED.check_quiet_reason,
                       check_reported_fingerprint = EXCLUDED.check_reported_fingerprint,
                       check_last_count = EXCLUDED.check_last_count,
                       check_last_probe_error = EXCLUDED.check_last_probe_error,
                       check_quiet_streak = EXCLUDED.check_quiet_streak,
                       check_last_checked_at = EXCLUDED.check_last_checked_at,
                       check_last_notified_at = EXCLUDED.check_last_notified_at,
                       updated_at = now()"#,
            )
            .bind(subscription_id)
            .bind(company_id)
            .bind(outcome.as_str())
            .bind(next.last_outcome.map(OutcomeKind::as_str))
            .bind(eval.quiet_reason())
            .bind(next.reported_fingerprint.as_deref())
            .bind(next.last_count)
            .bind(next.last_probe_error.as_deref())
            .bind(next.quiet_streak)
            .bind(eval.checked_at)
            .bind(
                next.last_notified_at
                    .and_then(|secs| DateTime::<Utc>::from_timestamp(secs, 0)),
            )
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

/// Pool form of [`record_attempt_tx`] for callers outside a transaction.
pub(crate) async fn record_attempt(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    outcome: AttemptOutcome,
    check: Option<&CheckEvaluation>,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    record_attempt_tx(&mut tx, company_id, subscription_id, outcome, check).await?;
    tx.commit().await
}

/// Record a quiet occurrence: the state row, plus one delivery-log row only
/// when the subscription enters quiet. No governance event.
pub(crate) async fn record_quiet_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    subscription_id: Uuid,
    eval: &CheckEvaluation,
) -> Result<(), sqlx::Error> {
    record_attempt_tx(tx, company_id, subscription_id, AttemptOutcome::Quiet, Some(eval)).await?;
    if eval.decision.transition {
        sqlx::query(
            r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
               VALUES ($1, $2, 'quiet', $3)"#,
        )
        .bind(company_id)
        .bind(subscription_id)
        .bind(SqlxJson(eval.summary()))
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Record that a subscription's check block is invalid. The attempt advances
/// the interval watermark, and the error is logged once per distinct message
/// so a broken config neither floods tasks nor floods the log.
pub(crate) async fn record_invalid_check(
    pool: &PgPool,
    company_id: Uuid,
    subscription_id: Uuid,
    error: &TriggerCheckError,
) -> Result<(), sqlx::Error> {
    let message = error.to_string();
    let mut tx = pool.begin().await?;
    let previous_error: Option<String> = sqlx::query_scalar(
        r#"SELECT detail->>'error' FROM company_trigger_delivery_log
           WHERE subscription_id = $1
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(subscription_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    record_attempt_tx(
        &mut tx,
        company_id,
        subscription_id,
        AttemptOutcome::InvalidCheck,
        None,
    )
    .await?;
    if previous_error.as_deref() != Some(message.as_str()) {
        sqlx::query(
            r#"INSERT INTO company_trigger_delivery_log (company_id, subscription_id, outcome, detail)
               VALUES ($1, $2, 'error', $3)"#,
        )
        .bind(company_id)
        .bind(subscription_id)
        .bind(SqlxJson(json!({ "reason": "invalid_check", "error": message })))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}
