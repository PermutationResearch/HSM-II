//! Replanner — the ATG feedback loop, approval-gated.
//!
//! Watches the task graph for atoms whose latest agent run failed and turns
//! each failure into a *recovery proposal*: a `requires_human = true` child
//! task carrying the failure evidence and the graph-surgery options (retry,
//! re-decompose, cancel downstream). Proposals land in the Approvals inbox —
//! the replanner never mutates the graph silently. Downstream atoms stay
//! blocked naturally because their dependency edges point at the failed task.
//!
//! Fail-soft loop in the daemon-scheduler mold: one tokio task, per-row errors
//! logged and skipped, `HSM_REPLANNER=0` disables. One proposal per failed
//! task (deduped on an open child proposal), one governance receipt per
//! proposal.

use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use super::http_tasks::next_task_display_number_tx;

const RECEIPT_REPLAN_PROPOSAL: &str = "authored_replan_proposal";
const RECEIPT_REPLAN_RETRY_APPLIED: &str = "authored_replan_retry_applied";
const RECEIPT_REPLAN_REDECOMPOSE_APPLIED: &str = "authored_replan_redecompose_applied";
const RECEIPT_REPLAN_CANCEL_DOWNSTREAM_APPLIED: &str = "authored_replan_cancel_downstream_applied";
const RECEIPT_REPLAN_PROPOSAL_OBSOLETED: &str = "recovery_proposal_obsoleted";
const REDECOMPOSE_REPLACEMENT_MARKER: &str = "redecompose_replacement";
pub(crate) const PROPOSAL_MARKER: &str = "replan_proposal";
const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

pub(crate) async fn append_recovery_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: serde_json::Value,
) -> Result<(), sqlx::Error> {
    let envelope = recovery_event_envelope(proposal_id, failed_task_id, payload);
    super::execution_log::append_tx(tx, proposal_id, company_id, event_type, actor, envelope)
        .await?;
    Ok(())
}

fn recovery_event_envelope(
    proposal_id: Uuid,
    failed_task_id: Uuid,
    payload: serde_json::Value,
) -> serde_json::Value {
    let mut envelope = payload.as_object().cloned().unwrap_or_default();
    envelope.insert(
        "schema".into(),
        json!("company_os.recovery_proposal_event.v1"),
    );
    envelope.insert("proposal_task_id".into(), json!(proposal_id));
    envelope.insert("failed_task_id".into(), json!(failed_task_id));
    serde_json::Value::Object(envelope)
}

pub(crate) async fn append_recovery_event_once_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: serde_json::Value,
) -> Result<bool, sqlx::Error> {
    let expected_payload = recovery_event_envelope(proposal_id, failed_task_id, payload);
    let existing: Option<(String, SqlxJson<serde_json::Value>)> = sqlx::query_as(
        "SELECT actor,payload FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type=$3",
    )
    .bind(proposal_id)
    .bind(company_id)
    .bind(event_type)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((existing_actor, existing_payload)) = existing {
        let same_approval = event_type == "recovery_proposal_approved"
            && existing_payload
                .0
                .get("recovery")
                .and_then(|value| value.as_str())
                .is_some()
            && existing_payload.0.get("recovery") == expected_payload.get("recovery");
        if (existing_actor == actor && existing_payload.0 == expected_payload) || same_approval {
            return Ok(false);
        }
        return Err(sqlx::Error::Protocol(format!(
            "conflicting recovery event replay for proposal {proposal_id} event {event_type}"
        )));
    }
    super::execution_log::append_tx(
        tx,
        proposal_id,
        company_id,
        event_type,
        actor,
        expected_payload,
    )
    .await?;
    Ok(true)
}

pub(crate) async fn enqueue_approved_recovery_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
    action: RecoveryAction,
) -> Result<bool, sqlx::Error> {
    let approval_event_seq: i64 = sqlx::query_scalar(
        r#"SELECT seq
             FROM task_events
            WHERE task_id=$1 AND company_id=$2
              AND event_type='recovery_proposal_approved'
              AND payload->>'failed_task_id'=$3
              AND payload->>'recovery'=$4
            ORDER BY seq DESC
            LIMIT 1"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .bind(failed_task_id.to_string())
    .bind(action.slug())
    .fetch_one(&mut **tx)
    .await?;
    let inserted = sqlx::query_scalar::<_, bool>(
        r#"INSERT INTO company_recovery_execution_outbox
             (company_id,proposal_task_id,failed_task_id,action,approval_event_seq)
           VALUES($1,$2,$3,$4,$5)
           ON CONFLICT(company_id,proposal_task_id) DO NOTHING
           RETURNING true"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(failed_task_id)
    .bind(action.slug())
    .bind(approval_event_seq)
    .fetch_optional(&mut **tx)
    .await?
    .is_some();
    if inserted {
        // An approved recovery is a human decision waiting on a machine. The
        // claim loop that executes it runs on the replanner's interval, so
        // without this the operator's approval sits in the outbox for up to a
        // full tick after they granted it. Queued until this transaction
        // commits, so a rolled-back approval wakes nobody.
        if let Err(error) = super::work_wake::wake_in_tx(tx, super::work_wake::REPLANNER).await {
            tracing::warn!(
                target: "hsm_replanner",
                %proposal_id,
                "could not publish a replanner wake for an approved recovery: {error}"
            );
        }
        return Ok(true);
    }
    let exact: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM company_recovery_execution_outbox
              WHERE company_id=$1 AND proposal_task_id=$2 AND failed_task_id=$3
                AND action=$4 AND approval_event_seq=$5
           )"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(failed_task_id)
    .bind(action.slug())
    .bind(approval_event_seq)
    .fetch_one(&mut **tx)
    .await?;
    if !exact {
        return Err(sqlx::Error::Protocol(format!(
            "conflicting recovery enqueue for proposal {proposal_id}"
        )));
    }
    Ok(false)
}

fn replanner_enabled() -> bool {
    std::env::var("HSM_REPLANNER")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

pub fn start_replanner(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !replanner_enabled() {
        tracing::info!(target: "hsm_replanner", "replanner disabled via HSM_REPLANNER=0");
        return None;
    }
    // Derived from the wake target rather than written out, so the supervisor
    // name and the channel the listener routes to cannot drift apart. When they
    // do drift the loop keeps reporting healthy and simply never receives a
    // wake, which reads as ordinary backstop latency.
    const NAME: &str = super::work_wake::REPLANNER.worker();
    Some(super::worker_supervisor::spawn_supervised_loop(
        NAME,
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match replanner_tick(&pool).await {
                        Ok(()) => super::worker_supervisor::heartbeat(NAME),
                        Err(error) => {
                            super::worker_supervisor::tick_failed(NAME, "replanner_tick_failed");
                            tracing::warn!(target: "hsm_replanner", "replanner tick failed: {error}");
                        }
                    }
                    super::worker_supervisor::wait_for_work(NAME, TICK_INTERVAL).await;
                }
            }
        },
    ))
}

#[derive(sqlx::FromRow)]
struct FailedTaskRow {
    task_id: Uuid,
    company_id: Uuid,
    title: String,
    failure_summary: Option<String>,
    dependents: i64,
}

/// One pass: propose recovery for every task whose newest agent run failed and
/// that has no open recovery proposal yet.
pub async fn replanner_tick(pool: &PgPool) -> Result<(), sqlx::Error> {
    reconcile_existing_proposals(pool).await?;
    apply_approved_recoveries(pool).await?;

    let failed = sqlx::query_as::<_, FailedTaskRow>(
        r#"SELECT t.id AS task_id, t.company_id, t.title,
                  lr.summary AS failure_summary,
                  (SELECT count(*) FROM task_dependencies d WHERE d.depends_on_task_id = t.id) AS dependents
           FROM tasks t
           JOIN LATERAL (
               SELECT ar.status, ar.summary
               FROM agent_runs ar
               WHERE ar.task_id = t.id
               ORDER BY ar.started_at DESC
               LIMIT 1
           ) lr ON TRUE
           WHERE t.state IN ('open', 'in_progress')
             AND lr.status = 'error'
             -- give retries/manual recovery a beat before proposing
             AND t.updated_at < now() - interval '2 minutes'
             -- one open proposal per failed task
             AND NOT EXISTS (
                 SELECT 1 FROM tasks p
                 WHERE p.parent_task_id = t.id
                   AND p.state NOT IN ('done', 'closed', 'cancelled')
                   AND p.capability_refs @> jsonb_build_array(jsonb_build_object('kind', 'replanner', 'ref', $1::text))
             )
           ORDER BY t.updated_at ASC
           LIMIT 20"#,
    )
    .bind(PROPOSAL_MARKER)
    .fetch_all(pool)
    .await?;

    for row in failed {
        if let Err(e) = propose_recovery(pool, &row).await {
            tracing::warn!(
                target: "hsm_replanner",
                task_id = %row.task_id,
                error = %e,
                "recovery proposal failed; skipping"
            );
        }
    }
    Ok(())
}

/// Repair proposals created before immutable recovery events existed and
/// retire any proposal whose failed parent is already terminal. This runs
/// before approved recovery consumption so stale graph surgery cannot apply
/// after canonical Beads reconciliation has retired the parent projection.
async fn reconcile_existing_proposals(pool: &PgPool) -> Result<(), sqlx::Error> {
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT proposal.id
           FROM tasks proposal
           JOIN tasks parent
             ON parent.id=proposal.parent_task_id
            AND parent.company_id=proposal.company_id
           WHERE proposal.capability_refs @>
                 jsonb_build_array(jsonb_build_object('kind','replanner','ref',$1::text))
             AND (
               NOT EXISTS (
                 SELECT 1 FROM task_events event
                  WHERE event.task_id=proposal.id
                    AND event.company_id=proposal.company_id
                    AND event.event_type='recovery_proposal_created'
               )
               OR (
                 proposal.state NOT IN ('done','closed','cancelled')
                 AND parent.state IN ('done','closed','cancelled')
               )
             )
           ORDER BY proposal.created_at ASC
           LIMIT 100"#,
    )
    .bind(PROPOSAL_MARKER)
    .fetch_all(pool)
    .await?;

    for proposal_id in candidates {
        let mut tx = pool.begin().await?;
        let row: Option<(Uuid, Uuid, String, String, Option<String>, Option<String>)> =
            sqlx::query_as(
                r#"SELECT proposal.company_id, parent.id, proposal.state, parent.state,
                      proposal.specification,
                      (SELECT event.payload->>'source_revision'
                         FROM task_events event
                        WHERE event.task_id=parent.id
                          AND event.company_id=parent.company_id
                          AND event.payload ? 'source_revision'
                        ORDER BY event.seq DESC
                        LIMIT 1) AS source_revision
                 FROM tasks proposal
                 JOIN tasks parent
                   ON parent.id=proposal.parent_task_id
                  AND parent.company_id=proposal.company_id
                WHERE proposal.id=$1
                  AND proposal.capability_refs @>
                      jsonb_build_array(jsonb_build_object('kind','replanner','ref',$2::text))
                FOR UPDATE OF parent, proposal"#,
            )
            .bind(proposal_id)
            .bind(PROPOSAL_MARKER)
            .fetch_optional(&mut *tx)
            .await?;
        let Some((
            company_id,
            failed_task_id,
            proposal_state,
            parent_state,
            specification,
            source_revision,
        )) = row
        else {
            tx.rollback().await?;
            continue;
        };

        let event_types: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND company_id=$2",
        )
        .bind(proposal_id)
        .bind(company_id)
        .fetch_all(&mut *tx)
        .await?;
        if !event_types
            .iter()
            .any(|event| event == "recovery_proposal_created")
        {
            let evidence_digest = specification
                .as_deref()
                .map(|value| format!("sha256:{:x}", Sha256::digest(value.as_bytes())));
            append_recovery_event_tx(
                &mut tx,
                company_id,
                proposal_id,
                failed_task_id,
                "recovery_proposal_created",
                "replanner",
                json!({
                    "backfilled": true,
                    "historical_specification_digest": evidence_digest,
                    "historical_specification_present": specification.is_some(),
                }),
            )
            .await?;
        }
        if !event_types
            .iter()
            .any(|event| event == "recovery_proposal_human_required")
        {
            append_recovery_event_tx(
                &mut tx,
                company_id,
                proposal_id,
                failed_task_id,
                "recovery_proposal_human_required",
                "replanner",
                json!({
                    "backfilled": true,
                    "options": ["retry", "re-decompose", "cancel downstream"],
                    "default": "retry",
                }),
            )
            .await?;
        }

        if !matches!(proposal_state.as_str(), "done" | "closed" | "cancelled")
            && matches!(parent_state.as_str(), "done" | "closed" | "cancelled")
        {
            let reason = format!("replanner:obsolete_parent_{parent_state}");
            super::task_state::transition_tx(
                &mut tx,
                proposal_id,
                company_id,
                None,
                super::task_state::TaskState::Cancelled,
                "replanner",
                &reason,
            )
            .await?;
            sqlx::query(
                r#"UPDATE tasks
                      SET requires_human=false,
                          checked_out_by=NULL, checked_out_until=NULL,
                          status_reason=$2, updated_at=now()
                    WHERE id=$1"#,
            )
            .bind(proposal_id)
            .bind(&reason)
            .execute(&mut *tx)
            .await?;
            append_recovery_event_once_tx(
                &mut tx,
                company_id,
                proposal_id,
                failed_task_id,
                "recovery_proposal_obsolete",
                "replanner",
                json!({
                    "parent_state": parent_state,
                    "reason": "failed parent became terminal before recovery application",
                    "source_revision": source_revision.clone(),
                }),
            )
            .await?;
            append_recovery_event_once_tx(
                &mut tx,
                company_id,
                proposal_id,
                failed_task_id,
                "recovery_proposal_terminal",
                "replanner",
                json!({
                    "state": "cancelled",
                    "reason": "obsolete_parent_terminal",
                    "source_revision": source_revision.clone(),
                }),
            )
            .await?;
            insert_applied_receipt_tx(
                &mut tx,
                company_id,
                proposal_id,
                RECEIPT_REPLAN_PROPOSAL_OBSOLETED,
                json!({
                    "proposal_task_id": proposal_id,
                    "failed_task_id": failed_task_id,
                    "parent_state": parent_state,
                    "source_revision": source_revision,
                }),
            )
            .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecoveryAction {
    Retry,
    Redecompose,
    CancelDownstream,
}

impl RecoveryAction {
    fn from_slug(value: &str) -> Option<Self> {
        match value {
            "retry" => Some(Self::Retry),
            "redecompose" => Some(Self::Redecompose),
            "cancel_downstream" => Some(Self::CancelDownstream),
            _ => None,
        }
    }

    pub(crate) fn from_status_reason(reason: Option<&str>) -> Option<Self> {
        let normalized = reason.unwrap_or("policy:auto").trim().to_ascii_lowercase();
        if normalized.contains("cancel downstream")
            || normalized.contains("cancel_downstream")
            || normalized.contains("cancel-downstream")
        {
            Some(Self::CancelDownstream)
        } else if normalized.contains("re-decompose")
            || normalized.contains("redecompose")
            || normalized.contains("re_decompose")
        {
            Some(Self::Redecompose)
        } else if normalized == "policy:auto" || normalized.contains("retry") {
            Some(Self::Retry)
        } else {
            None
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Redecompose => "redecompose",
            Self::CancelDownstream => "cancel_downstream",
        }
    }
}

#[derive(sqlx::FromRow)]
struct RecoveryExecutionClaim {
    id: Uuid,
    company_id: Uuid,
    proposal_task_id: Uuid,
    failed_task_id: Uuid,
    action: String,
    approval_event_seq: i64,
    lease_generation: Uuid,
    attempt_count: i32,
}

async fn claim_recovery_execution(
    pool: &PgPool,
) -> Result<Option<RecoveryExecutionClaim>, sqlx::Error> {
    sqlx::query_as(
        r#"WITH candidate AS (
             SELECT id
               FROM company_recovery_execution_outbox
              WHERE (status='pending' AND next_attempt_at <= now())
                 OR (status='executing' AND lease_expires_at <= now())
              ORDER BY created_at,id
              FOR UPDATE SKIP LOCKED
              LIMIT 1
           )
           UPDATE company_recovery_execution_outbox outbox
              SET status='executing', attempt_count=attempt_count+1,
                  lease_generation=gen_random_uuid(),
                  lease_expires_at=now()+interval '5 minutes',
                  last_error=NULL, updated_at=now()
             FROM candidate
            WHERE outbox.id=candidate.id
           RETURNING outbox.id,outbox.company_id,outbox.proposal_task_id,
                     outbox.failed_task_id,outbox.action,outbox.approval_event_seq,
                     outbox.lease_generation,outbox.attempt_count"#,
    )
    .fetch_optional(pool)
    .await
}

/// Delay before a recovery execution whose attempt `attempt_count` failed
/// transiently may be claimed again: 5 s, doubling, capped at 300 s.
///
/// The attempt number is the outbox's own `attempt_count`, which the claim
/// increments, so an attempt whose lease expired after a crash counts too and
/// a restart neither resets nor skips the schedule. Only this pending-retry
/// delay changes; lease expiry still reclaims an abandoned `executing` row
/// without backoff, and transient errors still retry without a ceiling.
fn recovery_execution_retry_backoff_ms(attempt_count: i32) -> i64 {
    use company_os_core::step_policy::{FailureClass, RetryPolicy};

    let policy = RetryPolicy {
        max_attempts: u32::MAX,
        initial_backoff_ms: 5_000,
        max_backoff_ms: 300_000,
        backoff_multiplier: 2.0,
        retryable: Some(vec![FailureClass::Transient]),
    };
    let next_attempt = u32::try_from(attempt_count.max(1))
        .unwrap_or(1)
        .saturating_add(1);
    i64::try_from(policy.backoff_for(next_attempt)).unwrap_or(300_000)
}

fn recovery_execution_error_is_terminal(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Protocol(_) | sqlx::Error::RowNotFound => true,
        sqlx::Error::Database(database) => database
            .code()
            .as_deref()
            .is_some_and(|code| code.starts_with("22") || code.starts_with("23")),
        // Configuration/type/column/codec mismatches indicate a code or schema
        // bug in this query, not a transient condition: retrying can never
        // succeed, so treat them as terminal instead of retrying forever.
        sqlx::Error::Configuration(_)
        | sqlx::Error::TypeNotFound { .. }
        | sqlx::Error::ColumnIndexOutOfBounds { .. }
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::Encode(_)
        | sqlx::Error::Decode(_) => true,
        _ => false,
    }
}

async fn record_recovery_execution_error(
    pool: &PgPool,
    claim: &RecoveryExecutionClaim,
    error: &sqlx::Error,
) -> Result<(), sqlx::Error> {
    let bounded = super::work_package_governance::redact_secret_text(&error.to_string())
        .chars()
        .take(1000)
        .collect::<String>();
    let mut tx = pool.begin().await?;
    // Match the decision-handler order: proposal first, outbox second. This
    // prevents approval retries and executor settlement from deadlocking.
    let proposal_exists = sqlx::query_scalar::<_, bool>(
        "SELECT true FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(claim.proposal_task_id)
    .bind(claim.company_id)
    .fetch_optional(&mut *tx)
    .await?
    .is_some();
    if !proposal_exists {
        tx.rollback().await?;
        return Ok(());
    }
    let terminal = recovery_execution_error_is_terminal(error);
    let event_type = if terminal {
        "recovery_proposal_execution_failed"
    } else {
        "recovery_proposal_execution_retry_scheduled"
    };
    let receipt_action = if terminal {
        "recovery_execution_failed"
    } else {
        "recovery_execution_retry_scheduled"
    };
    let still_owned: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM company_recovery_execution_outbox
              WHERE id=$1 AND status='executing' AND lease_generation=$2
           )"#,
    )
    .bind(claim.id)
    .bind(claim.lease_generation)
    .fetch_one(&mut *tx)
    .await?;
    if still_owned {
        append_recovery_event_tx(
            &mut tx,
            claim.company_id,
            claim.proposal_task_id,
            claim.failed_task_id,
            event_type,
            "replanner",
            json!({
                "execution_id":claim.id,
                "approval_event_seq":claim.approval_event_seq,
                "lease_generation":claim.lease_generation,
                "error":bounded,
                "terminal":terminal,
                "attempt_count":claim.attempt_count,
            }),
        )
        .await?;
        insert_applied_receipt_tx(
            &mut tx,
            claim.company_id,
            claim.proposal_task_id,
            receipt_action,
            json!({
                "proposal_task_id":claim.proposal_task_id,
                "failed_task_id":claim.failed_task_id,
                "execution_id":claim.id,
                "approval_event_seq":claim.approval_event_seq,
                "lease_generation":claim.lease_generation,
                "terminal":terminal,
            }),
        )
        .await?;
        let status = if terminal { "failed" } else { "pending" };
        let updated = sqlx::query(
            r#"UPDATE company_recovery_execution_outbox
                  SET status=$3, lease_generation=NULL, lease_expires_at=NULL,
                      next_attempt_at=CASE WHEN $3='pending'
                        THEN now()+($4::bigint * INTERVAL '1 millisecond')
                        ELSE next_attempt_at END,
                      last_error=$5, updated_at=now()
                WHERE id=$1 AND status='executing' AND lease_generation=$2"#,
        )
        .bind(claim.id)
        .bind(claim.lease_generation)
        .bind(status)
        .bind(recovery_execution_retry_backoff_ms(claim.attempt_count))
        .bind(&bounded)
        .execute(&mut *tx)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(sqlx::Error::Protocol(
                "recovery execution error recorder lost its lease fence".into(),
            ));
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn apply_claimed_recovery(
    pool: &PgPool,
    claim: &RecoveryExecutionClaim,
) -> Result<(), sqlx::Error> {
    let action = RecoveryAction::from_slug(&claim.action).ok_or_else(|| {
        sqlx::Error::Protocol(format!(
            "unsupported queued recovery action {}",
            claim.action
        ))
    })?;
    let mut tx = pool.begin().await?;
    let task_states: Option<(String, String)> = sqlx::query_as(
        r#"SELECT proposal.state,parent.state
             FROM tasks proposal
             JOIN tasks parent ON parent.id=proposal.parent_task_id
                              AND parent.company_id=proposal.company_id
            WHERE proposal.id=$1 AND proposal.company_id=$2 AND parent.id=$3
            FOR UPDATE OF proposal,parent"#,
    )
    .bind(claim.proposal_task_id)
    .bind(claim.company_id)
    .bind(claim.failed_task_id)
    .fetch_optional(&mut *tx)
    .await?;
    let owned = sqlx::query_scalar::<_, bool>(
        r#"SELECT true FROM company_recovery_execution_outbox
            WHERE id=$1 AND company_id=$2 AND proposal_task_id=$3
              AND failed_task_id=$4 AND action=$5 AND approval_event_seq=$6
              AND status='executing' AND lease_generation=$7
              AND lease_expires_at > now()
            FOR UPDATE"#,
    )
    .bind(claim.id)
    .bind(claim.company_id)
    .bind(claim.proposal_task_id)
    .bind(claim.failed_task_id)
    .bind(action.slug())
    .bind(claim.approval_event_seq)
    .bind(claim.lease_generation)
    .fetch_optional(&mut *tx)
    .await?;
    if owned.is_none() {
        tx.rollback().await?;
        return Ok(());
    }
    let Some((proposal_state, parent_state)) = task_states else {
        return Err(sqlx::Error::Protocol(
            "queued recovery task identity disappeared".into(),
        ));
    };
    if proposal_state != "in_progress" {
        return Err(sqlx::Error::Protocol(format!(
            "queued recovery proposal is not executable: {proposal_state}"
        )));
    }
    if matches!(parent_state.as_str(), "done" | "closed" | "cancelled") {
        return Err(sqlx::Error::Protocol(format!(
            "queued recovery parent became terminal: {parent_state}"
        )));
    }

    // The runtime role cannot rewrite any field of a settled task. Apply the
    // approved metadata while the locked proposal is still executable; a
    // settlement refusal rolls this update back with the rest of the transaction.
    sqlx::query(
        r#"UPDATE tasks
              SET requires_human=false,status_reason=$2,updated_at=now()
            WHERE id=$1"#,
    )
    .bind(claim.proposal_task_id)
    .bind(format!("replanner:approved_{}_applied", action.slug()))
    .execute(&mut *tx)
    .await?;
    let terminal = super::task_terminal_settlement::settle_task_terminal_tx(
        &mut tx,
        claim.company_id,
        claim.proposal_task_id,
        super::task_terminal_settlement::TerminalTaskState::Done,
        None,
    )
    .await?;
    if let Err(refusal) = terminal {
        return Err(sqlx::Error::Protocol(format!(
            "recovery proposal terminal settlement refused: {}",
            refusal.code()
        )));
    }
    let result = match action {
        RecoveryAction::Retry => {
            apply_retry_tx(
                &mut tx,
                claim.company_id,
                claim.proposal_task_id,
                claim.failed_task_id,
            )
            .await?
        }
        RecoveryAction::Redecompose => {
            apply_redecompose_tx(
                &mut tx,
                claim.company_id,
                claim.proposal_task_id,
                claim.failed_task_id,
            )
            .await?
        }
        RecoveryAction::CancelDownstream => {
            apply_cancel_downstream_tx(
                &mut tx,
                claim.company_id,
                claim.proposal_task_id,
                claim.failed_task_id,
            )
            .await?
        }
    };
    let execution_evidence = json!({
        "execution_id": claim.id,
        "approval_event_seq": claim.approval_event_seq,
        "lease_generation": claim.lease_generation,
        "attempt_action": action.slug(),
    });
    insert_applied_receipt_tx(
        &mut tx,
        claim.company_id,
        claim.proposal_task_id,
        "recovery_execution_applied",
        json!({
            "proposal_task_id":claim.proposal_task_id,
            "failed_task_id":claim.failed_task_id,
            "execution":execution_evidence.clone(),
        }),
    )
    .await?;
    append_recovery_event_tx(
        &mut tx,
        claim.company_id,
        claim.proposal_task_id,
        claim.failed_task_id,
        "recovery_proposal_applied",
        "replanner",
        json!({"result":result,"execution":execution_evidence.clone()}),
    )
    .await?;
    append_recovery_event_tx(
        &mut tx,
        claim.company_id,
        claim.proposal_task_id,
        claim.failed_task_id,
        "recovery_proposal_terminal",
        "replanner",
        json!({
            "state":"done",
            "recovery":action.slug(),
            "execution":execution_evidence,
        }),
    )
    .await?;
    let applied = sqlx::query(
        r#"UPDATE company_recovery_execution_outbox
              SET status='applied', lease_generation=NULL, lease_expires_at=NULL,
                  applied_at=now(), updated_at=now()
            WHERE id=$1 AND status='executing' AND lease_generation=$2"#,
    )
    .bind(claim.id)
    .bind(claim.lease_generation)
    .execute(&mut *tx)
    .await?;
    if applied.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol(
            "recovery execution lease fence was lost before commit".into(),
        ));
    }
    tx.commit().await?;
    Ok(())
}

/// Drain approvals enqueued atomically by the normal task-decision endpoint.
/// Claims use SKIP LOCKED and an expiring generation fence, so a crashed
/// replanner can be restarted without duplicating graph surgery.
async fn apply_approved_recoveries(pool: &PgPool) -> Result<(), sqlx::Error> {
    for _ in 0..20 {
        let Some(claim) = claim_recovery_execution(pool).await? else {
            break;
        };
        if let Err(error) = apply_claimed_recovery(pool, &claim).await {
            record_recovery_execution_error(pool, &claim, &error).await?;
            tracing::warn!(
                target: "hsm_replanner",
                proposal_task_id = %claim.proposal_task_id,
                lease_generation = %claim.lease_generation,
                %error,
                "approved recovery execution failed"
            );
        }
    }
    Ok(())
}

async fn insert_applied_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    failed_task_id: Uuid,
    action: &str,
    payload: serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, 'replanner', $2, 'task', $3, $4, 'system')"#,
    )
    .bind(company_id)
    .bind(action)
    .bind(failed_task_id.to_string())
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn apply_retry_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
) -> Result<serde_json::Value, sqlx::Error> {
    super::task_state::transition_tx(
        tx,
        failed_task_id,
        company_id,
        None,
        super::task_state::TaskState::Open,
        "replanner",
        "replanner:approved_retry",
    )
    .await?;
    sqlx::query(
        r#"UPDATE tasks
           SET checked_out_by=NULL, checked_out_until=NULL,
               status_reason='replanner:approved_retry', updated_at=now()
           WHERE id=$1 AND company_id=$2"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    let result = json!({
        "failed_task_id": failed_task_id,
        "resulting_state": "open",
        "recovery": "retry",
    });
    insert_applied_receipt_tx(
        tx,
        company_id,
        failed_task_id,
        RECEIPT_REPLAN_RETRY_APPLIED,
        json!({"proposal_task_id":proposal_id,"result":result.clone()}),
    )
    .await?;
    Ok(result)
}

async fn apply_redecompose_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
) -> Result<serde_json::Value, sqlx::Error> {
    let failed = sqlx::query(
        r#"SELECT title, owner_persona, priority, primary_goal_id, parent_task_id,
                  blocked_by_task_id
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let title = failed.get::<String, _>("title");
    let owner = failed
        .get::<Option<String>, _>("owner_persona")
        .filter(|owner| !owner.trim().is_empty())
        .unwrap_or_else(|| "planner".to_string());
    let priority = failed.get::<i32, _>("priority");
    let primary_goal_id = failed.get::<Option<Uuid>, _>("primary_goal_id");
    let parent_task_id = failed.get::<Option<Uuid>, _>("parent_task_id");
    let blocked_by_task_id = failed.get::<Option<Uuid>, _>("blocked_by_task_id");
    let display_number = next_task_display_number_tx(tx, company_id).await?;
    let replacement_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks
           (company_id, title, specification, state, owner_persona, priority,
            display_number, primary_goal_id, parent_task_id, blocked_by_task_id,
            capability_refs)
           VALUES ($1,$2,$3,'open',$4,$5,$6,$7,$8,$9,$10)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!("Re-decompose: {title}"))
    .bind(format!(
        "Replace failed task `{failed_task_id}` with a validated atomic plan. Use company_plan_materialize to persist replacement atoms and dependency edges before marking this planning task done."
    ))
    .bind(owner)
    .bind(priority)
    .bind(display_number)
    .bind(primary_goal_id)
    .bind(parent_task_id)
    .bind(blocked_by_task_id)
    .bind(SqlxJson(json!([
        { "kind": "replanner", "ref": REDECOMPOSE_REPLACEMENT_MARKER, "role": "advisory" },
        { "kind": "replaces_task", "ref": failed_task_id.to_string(), "role": "advisory" }
    ])))
    .fetch_one(&mut **tx)
    .await?;
    // A replacement continues the failed task's work even when that task was
    // bound directly and its parent (if any) was not.
    super::human_preferences::inherit_task_subject_tx(
        tx,
        company_id,
        replacement_id,
        failed_task_id,
    )
    .await?;

    let copied_prerequisites = sqlx::query(
        r#"INSERT INTO task_dependencies
           (company_id, task_id, depends_on_task_id, created_by)
           SELECT company_id, $2, depends_on_task_id, 'replanner'
           FROM task_dependencies
           WHERE company_id=$1 AND task_id=$3
           ON CONFLICT (task_id, depends_on_task_id) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(replacement_id)
    .bind(failed_task_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    let rewired_dependents = sqlx::query(
        r#"UPDATE task_dependencies
           SET depends_on_task_id=$3, created_by='replanner'
           WHERE company_id=$1 AND depends_on_task_id=$2"#,
    )
    .bind(company_id)
    .bind(failed_task_id)
    .bind(replacement_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE tasks SET blocked_by_task_id=$3 WHERE company_id=$1 AND blocked_by_task_id=$2",
    )
    .bind(company_id)
    .bind(failed_task_id)
    .bind(replacement_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query("DELETE FROM task_dependencies WHERE company_id=$1 AND task_id=$2")
        .bind(company_id)
        .bind(failed_task_id)
        .execute(&mut **tx)
        .await?;
    super::task_state::transition_tx(
        tx,
        failed_task_id,
        company_id,
        None,
        super::task_state::TaskState::Cancelled,
        "replanner",
        "replanner:replaced_by_redecomposition",
    )
    .await?;
    sqlx::query(
        r#"UPDATE tasks
           SET checked_out_by=NULL, checked_out_until=NULL,
               status_reason='replanner:replaced_by_redecomposition', updated_at=now()
           WHERE id=$1 AND company_id=$2"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    let result = json!({
        "failed_task_id": failed_task_id,
        "replacement_task_id": replacement_id,
        "copied_prerequisites": copied_prerequisites,
        "rewired_dependents": rewired_dependents,
        "resulting_state": "cancelled",
        "recovery": "re-decompose",
    });
    insert_applied_receipt_tx(
        tx,
        company_id,
        failed_task_id,
        RECEIPT_REPLAN_REDECOMPOSE_APPLIED,
        json!({"proposal_task_id":proposal_id,"result":result.clone()}),
    )
    .await?;
    Ok(result)
}

async fn apply_cancel_downstream_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    failed_task_id: Uuid,
) -> Result<serde_json::Value, sqlx::Error> {
    let cancelled_ids = sqlx::query_scalar::<_, Vec<Uuid>>(
        r#"WITH RECURSIVE branch(id) AS (
               SELECT $1::uuid
               UNION
               SELECT child.id
               FROM branch parent
               JOIN tasks child
                 ON child.company_id=$2
                AND (
                    child.blocked_by_task_id=parent.id
                    OR EXISTS (
                        SELECT 1 FROM task_dependencies d
                        WHERE d.company_id=$2
                          AND d.task_id=child.id
                          AND d.depends_on_task_id=parent.id
                    )
                )
           ), cancelled AS (
               UPDATE tasks
               SET state='cancelled', checked_out_by=NULL, checked_out_until=NULL,
                   status_reason='replanner:approved_cancel_downstream', updated_at=now()
               WHERE company_id=$2
                 AND id IN (SELECT id FROM branch)
                 AND state NOT IN ('done','closed','cancelled')
               RETURNING id
           )
           SELECT COALESCE(array_agg(id), ARRAY[]::uuid[]) FROM cancelled"#,
    )
    .bind(failed_task_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await?;
    let result = json!({
        "failed_task_id": failed_task_id,
        "cancelled_task_ids": cancelled_ids,
        "cancelled_count": cancelled_ids.len(),
        "recovery": "cancel downstream",
    });
    insert_applied_receipt_tx(
        tx,
        company_id,
        failed_task_id,
        RECEIPT_REPLAN_CANCEL_DOWNSTREAM_APPLIED,
        json!({"proposal_task_id":proposal_id,"result":result.clone()}),
    )
    .await?;
    Ok(result)
}

async fn propose_recovery(pool: &PgPool, failed: &FailedTaskRow) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    // Serialize proposal creation per failed atom. The outer NOT EXISTS is an
    // efficient scan filter, but only this in-transaction recheck closes the
    // concurrent-tick race.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(failed.task_id.to_string())
        .execute(&mut *tx)
        .await?;
    let already_open: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM tasks p
               WHERE p.parent_task_id=$1
                 AND p.state NOT IN ('done','closed','cancelled')
                 AND p.capability_refs @> jsonb_build_array(
                       jsonb_build_object('kind','replanner','ref',$2::text))
           )"#,
    )
    .bind(failed.task_id)
    .bind(PROPOSAL_MARKER)
    .fetch_one(&mut *tx)
    .await?;
    if already_open {
        tx.commit().await?;
        return Ok(());
    }
    let display_number = next_task_display_number_tx(&mut tx, failed.company_id).await?;
    let failure = failed
        .failure_summary
        .as_deref()
        .map(|s| s.chars().take(600).collect::<String>())
        .unwrap_or_else(|| "agent run failed with no summary".to_string());
    let failure = super::work_package_governance::redact_secret_text(&failure);
    let failure_evidence_digest = format!("sha256:{:x}", Sha256::digest(failure.as_bytes()));
    let specification = format!(
        "The latest agent run for task \"{}\" failed.\n\nFailure evidence:\n{}\n\nDownstream tasks blocked on this atom: {}.\n\nChoose one recovery:\n1. Retry — reset the task to open (same owner) and let the dispatcher re-run it.\n2. Re-decompose — replace this atom with a new plan via company_plan_materialize and cancel this task.\n3. Cancel downstream — cancel this task and every dependent branch if the goal no longer needs it.\n\nApproving this proposal means executing option 1 unless the approval note says otherwise.",
        failed.title, failure, failed.dependents,
    );
    let proposal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks
           (company_id, title, specification, state, priority, display_number,
            parent_task_id, requires_human, capability_refs)
           VALUES ($1, $2, $3, 'open', 3, $4, $5, true, $6)
           RETURNING id"#,
    )
    .bind(failed.company_id)
    .bind(format!(
        "Recovery: {}",
        failed.title.chars().take(120).collect::<String>()
    ))
    .bind(&specification)
    .bind(display_number)
    .bind(failed.task_id)
    .bind(SqlxJson(
        json!([{ "kind": "replanner", "ref": PROPOSAL_MARKER, "role": "advisory" }]),
    ))
    .fetch_one(&mut *tx)
    .await?;
    super::human_preferences::inherit_task_subject_tx(
        &mut tx,
        failed.company_id,
        proposal_id,
        failed.task_id,
    )
    .await?;
    append_recovery_event_tx(
        &mut tx,
        failed.company_id,
        proposal_id,
        failed.task_id,
        "recovery_proposal_created",
        "replanner",
        json!({
            "failure_evidence_digest": failure_evidence_digest.clone(),
            "dependents_blocked": failed.dependents,
        }),
    )
    .await?;
    append_recovery_event_tx(
        &mut tx,
        failed.company_id,
        proposal_id,
        failed.task_id,
        "recovery_proposal_human_required",
        "replanner",
        json!({
            "options": ["retry", "re-decompose", "cancel downstream"],
            "default": "retry",
        }),
    )
    .await?;
    // Trusted internal writer → origin='system' (table defaults to 'external').
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, origin)
           VALUES ($1, 'replanner', $2, 'task', $3, $4, 'system')"#,
    )
    .bind(failed.company_id)
    .bind(RECEIPT_REPLAN_PROPOSAL)
    .bind(failed.task_id.to_string())
    .bind(SqlxJson(json!({
        "proposal_task_id": proposal_id,
        "failed_task_id": failed.task_id,
        "failure_evidence_digest": failure_evidence_digest,
        "dependents_blocked": failed.dependents,
        "policy": "graph surgery is proposed to the approvals inbox, never applied silently",
    })))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(
        target: "hsm_replanner",
        failed_task_id = %failed.task_id,
        proposal_task_id = %proposal_id,
        company_id = %failed.company_id,
        "recovery proposal filed to approvals inbox"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn failed_run_yields_exactly_one_approval_gated_proposal(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('replanner', 'Replanner') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, state, display_number, updated_at)
               VALUES ($1, 'Ship the launch memo', 'in_progress', 1, now() - interval '10 minutes')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        sqlx::query(
            r#"INSERT INTO agent_runs (company_id, task_id, external_system, status, summary)
               VALUES ($1, $2, 'hsm_auto', 'error', 'worker crashed: provider timeout')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed failed run");

        replanner_tick(&pool).await.expect("tick");

        let (proposal_id, requires_human): (Uuid, bool) = sqlx::query_as(
            r#"SELECT id, requires_human
               FROM tasks WHERE company_id = $1 AND parent_task_id = $2"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("proposal row");
        assert!(requires_human, "graph surgery must wait on a human");
        let proposal_events: Vec<(i64, String)> =
            sqlx::query_as("SELECT seq,event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(proposal_id)
                .fetch_all(&pool)
                .await
                .expect("proposal lifecycle events");
        assert_eq!(
            proposal_events,
            vec![
                (1, "recovery_proposal_created".to_string()),
                (2, "recovery_proposal_human_required".to_string()),
            ],
            "the proposal must own its immutable creation history"
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND origin='system'",
        )
        .bind(company_id)
        .bind(RECEIPT_REPLAN_PROPOSAL)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(receipts, 1);

        // Idempotent: while the proposal is open, another tick adds nothing.
        replanner_tick(&pool).await.expect("second tick");
        let proposals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id = $1 AND parent_task_id = $2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("proposal count");
        assert_eq!(proposals, 1, "open proposal suppresses duplicates");
        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
                .bind(proposal_id)
                .fetch_one(&pool)
                .await
                .expect("proposal event count");
        assert_eq!(event_count, 2, "idempotent ticks add no duplicate events");
    }

    async fn seed_failed_task(pool: &sqlx::PgPool, slug: &str) -> FailedTaskRow {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, state, display_number, updated_at,
                                  checked_out_by, checked_out_until)
               VALUES ($1, 'Retry me', 'in_progress', 1, now() - interval '10 minutes',
                       'failed-worker', now() + interval '1 hour') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,summary) VALUES($1,$2,'hsm_auto','error','boom')",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(pool)
        .await
        .expect("seed run");
        FailedTaskRow {
            task_id,
            company_id,
            title: "Retry me".to_string(),
            failure_summary: Some("boom".to_string()),
            dependents: 0,
        }
    }

    async fn approve_and_enqueue(
        pool: &PgPool,
        failed: &FailedTaskRow,
        action: RecoveryAction,
    ) -> Uuid {
        let mut tx = pool.begin().await.expect("begin approval");
        let proposal_id: Uuid = sqlx::query_scalar(
            "UPDATE tasks SET state='in_progress',requires_human=false,status_reason=$2 WHERE parent_task_id=$1 RETURNING id",
        )
        .bind(failed.task_id)
        .bind(format!("policy:auto:{}", action.slug()))
        .fetch_one(&mut *tx)
        .await
        .expect("approve proposal");
        append_recovery_event_once_tx(
            &mut tx,
            failed.company_id,
            proposal_id,
            failed.task_id,
            "recovery_proposal_approved",
            "owner",
            json!({"decision_mode":"auto","recovery":action.slug()}),
        )
        .await
        .expect("append approval event");
        enqueue_approved_recovery_tx(
            &mut tx,
            failed.company_id,
            proposal_id,
            failed.task_id,
            action,
        )
        .await
        .expect("enqueue recovery");
        tx.commit().await.expect("commit approval");
        proposal_id
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_proposal_creation_is_deduplicated(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-concurrent").await;
        let (left, right) = tokio::join!(
            propose_recovery(&pool, &failed),
            propose_recovery(&pool, &failed)
        );
        left.expect("left proposal attempt");
        right.expect("right proposal attempt");

        let proposals: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id=$1 AND parent_task_id=$2",
        )
        .bind(failed.company_id)
        .bind(failed.task_id)
        .fetch_one(&pool)
        .await
        .expect("count proposals");
        assert_eq!(proposals, 1, "concurrent ticks must create one proposal");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approved_recovery_proposal_executes_retry(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-approved-retry").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id = approve_and_enqueue(&pool, &failed, RecoveryAction::Retry).await;

        replanner_tick(&pool)
            .await
            .expect("apply approved recovery");

        let (state, checked_out_by): (String, Option<String>) =
            sqlx::query_as("SELECT state, checked_out_by FROM tasks WHERE id=$1")
                .bind(failed.task_id)
                .fetch_one(&pool)
                .await
                .expect("failed task");
        assert_eq!(state, "open");
        assert_eq!(checked_out_by, None);
        let proposal_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(proposal_id)
            .fetch_one(&pool)
            .await
            .expect("proposal state");
        assert_eq!(proposal_state, "done");
        let proposal_events: Vec<(i64, String)> =
            sqlx::query_as("SELECT seq,event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(proposal_id)
                .fetch_all(&pool)
                .await
                .expect("proposal lifecycle events");
        assert_eq!(
            proposal_events,
            vec![
                (1, "recovery_proposal_created".to_string()),
                (2, "recovery_proposal_human_required".to_string()),
                (3, "recovery_proposal_approved".to_string()),
                (4, "recovery_proposal_applied".to_string()),
                (5, "recovery_proposal_terminal".to_string()),
            ]
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3 AND origin='system'",
        )
        .bind(failed.company_id)
        .bind(RECEIPT_REPLAN_RETRY_APPLIED)
        .bind(failed.task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("retry receipt");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approved_redecompose_replaces_atom_and_rewires_graph(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-approved-redecompose").await;
        let prerequisite_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Prerequisite','done',2) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed prerequisite");
        let dependent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Dependent','open',3) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed dependent");
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test'),($1,$4,$2,'test')",
        )
        .bind(failed.company_id)
        .bind(failed.task_id)
        .bind(prerequisite_id)
        .bind(dependent_id)
        .execute(&pool)
        .await
        .expect("seed graph");
        propose_recovery(&pool, &failed).await.expect("propose");
        approve_and_enqueue(&pool, &failed, RecoveryAction::Redecompose).await;

        replanner_tick(&pool).await.expect("apply re-decompose");

        let failed_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(failed.task_id)
            .fetch_one(&pool)
            .await
            .expect("failed state");
        assert_eq!(failed_state, "cancelled");
        let replacement_id: Uuid = sqlx::query_scalar(
            r#"SELECT id FROM tasks
               WHERE company_id=$1
                 AND capability_refs @> '[{"kind":"replanner","ref":"redecompose_replacement"}]'::jsonb"#,
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("replacement planning task");
        let edges: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT task_id, depends_on_task_id FROM task_dependencies WHERE company_id=$1 ORDER BY task_id, depends_on_task_id",
        )
        .bind(failed.company_id)
        .fetch_all(&pool)
        .await
        .expect("rewired edges");
        assert!(edges.contains(&(replacement_id, prerequisite_id)));
        assert!(edges.contains(&(dependent_id, replacement_id)));
        assert!(!edges
            .iter()
            .any(|edge| edge.0 == failed.task_id || edge.1 == failed.task_id));
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_replan_redecompose_applied' AND origin='system'",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approved_cancel_downstream_cancels_transitive_branch_only(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-approved-cancel-downstream").await;
        let child_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Child','open',2) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed child");
        let grandchild_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Grandchild','open',3) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed grandchild");
        let unrelated_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Unrelated','open',4) RETURNING id",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("seed unrelated");
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test'),($1,$4,$2,'test')",
        )
        .bind(failed.company_id)
        .bind(child_id)
        .bind(failed.task_id)
        .bind(grandchild_id)
        .execute(&pool)
        .await
        .expect("seed branch");
        propose_recovery(&pool, &failed).await.expect("propose");
        approve_and_enqueue(&pool, &failed, RecoveryAction::CancelDownstream).await;

        replanner_tick(&pool).await.expect("apply cancellation");

        let states: Vec<(Uuid, String)> =
            sqlx::query_as("SELECT id,state FROM tasks WHERE id=ANY($1) ORDER BY id")
                .bind(vec![failed.task_id, child_id, grandchild_id, unrelated_id])
                .fetch_all(&pool)
                .await
                .expect("branch states");
        for id in [failed.task_id, child_id, grandchild_id] {
            assert_eq!(
                states
                    .iter()
                    .find(|row| row.0 == id)
                    .map(|row| row.1.as_str()),
                Some("cancelled")
            );
        }
        assert_eq!(
            states
                .iter()
                .find(|row| row.0 == unrelated_id)
                .map(|row| row.1.as_str()),
            Some("open")
        );
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_replan_cancel_downstream_applied' AND origin='system'",
        )
        .bind(failed.company_id)
        .fetch_one(&pool)
        .await
        .expect("receipt");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn recovery_proposal_events_are_append_only_and_gap_free(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-event-tamper").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id: Uuid = sqlx::query_scalar("SELECT id FROM tasks WHERE parent_task_id=$1")
            .bind(failed.task_id)
            .fetch_one(&pool)
            .await
            .expect("proposal id");

        let update =
            sqlx::query("UPDATE task_events SET event_type='forged' WHERE task_id=$1 AND seq=1")
                .bind(proposal_id)
                .execute(&pool)
                .await
                .expect_err("task events must be immutable");
        assert_eq!(
            update.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );

        let delete = sqlx::query("DELETE FROM task_events WHERE task_id=$1 AND seq=1")
            .bind(proposal_id)
            .execute(&pool)
            .await
            .expect_err("task events must not be deletable");
        assert_eq!(
            delete.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );

        let wrong_parent = sqlx::query(
            r#"INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq)
               VALUES($1,$2,'recovery_proposal_applied','attacker',$3,3)"#,
        )
        .bind(proposal_id)
        .bind(failed.company_id)
        .bind(SqlxJson(json!({
            "schema":"company_os.recovery_proposal_event.v1",
            "proposal_task_id":proposal_id,
            "failed_task_id":Uuid::nil(),
        })))
        .execute(&pool)
        .await
        .expect_err("recovery event parent identity must match the proposal task");
        assert_eq!(
            wrong_parent
                .as_database_error()
                .and_then(|e| e.code())
                .as_deref(),
            Some("23514")
        );

        let gap = sqlx::query(
            r#"INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq)
               VALUES($1,$2,'forged_gap','attacker','{}',9)"#,
        )
        .bind(proposal_id)
        .bind(failed.company_id)
        .execute(&pool)
        .await
        .expect_err("direct gapped sequence must fail closed");
        assert_eq!(
            gap.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("23514")
        );

        let mut replay_tx = pool.begin().await.expect("begin conflicting replay");
        let conflict = append_recovery_event_once_tx(
            &mut replay_tx,
            failed.company_id,
            proposal_id,
            failed.task_id,
            "recovery_proposal_created",
            "different-actor",
            json!({"failure_digest":"different"}),
        )
        .await
        .expect_err("changed recovery evidence must not be silently deduplicated");
        assert!(
            matches!(&conflict, sqlx::Error::Protocol(message) if message.contains("conflicting recovery event replay")),
            "unexpected conflict error: {conflict:?}"
        );
        replay_tx.rollback().await.expect("rollback replay probe");

        sqlx::query("DELETE FROM companies WHERE id=$1")
            .bind(failed.company_id)
            .execute(&pool)
            .await
            .expect("company erasure must retain its supported cascade");
        let surviving_events: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1")
                .bind(failed.company_id)
                .fetch_one(&pool)
                .await
                .expect("count surviving company events");
        assert_eq!(surviving_events, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_drainers_apply_one_approved_recovery_exactly_once(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-concurrent-drain").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id = approve_and_enqueue(&pool, &failed, RecoveryAction::Retry).await;

        let (left, right) = tokio::join!(replanner_tick(&pool), replanner_tick(&pool));
        left.expect("left drain");
        right.expect("right drain");

        let outbox: (String, i32, Option<Uuid>) = sqlx::query_as(
            "SELECT status,attempt_count,lease_generation FROM company_recovery_execution_outbox WHERE proposal_task_id=$1",
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .expect("outbox");
        assert_eq!(outbox, ("applied".into(), 1, None));
        let evidence: (i64, i64) = sqlx::query_as(
            r#"SELECT
                 count(*) FILTER (WHERE event_type='recovery_proposal_applied'),
                 count(*) FILTER (WHERE event_type='recovery_proposal_terminal')
               FROM task_events WHERE task_id=$1"#,
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .expect("events");
        assert_eq!(evidence, (1, 1));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_execution_lease_is_reclaimed_after_restart(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-restart-reclaim").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id = approve_and_enqueue(&pool, &failed, RecoveryAction::Retry).await;
        let crashed_generation = Uuid::new_v4();
        sqlx::query(
            r#"UPDATE company_recovery_execution_outbox
                  SET status='executing',attempt_count=1,lease_generation=$2,
                      lease_expires_at=now()-interval '1 second'
                WHERE proposal_task_id=$1"#,
        )
        .bind(proposal_id)
        .bind(crashed_generation)
        .execute(&pool)
        .await
        .expect("simulate crashed executor");

        replanner_tick(&pool).await.expect("restart drain");

        let outbox: (String, i32, Option<Uuid>) = sqlx::query_as(
            "SELECT status,attempt_count,lease_generation FROM company_recovery_execution_outbox WHERE proposal_task_id=$1",
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .expect("reclaimed outbox");
        assert_eq!(outbox, ("applied".into(), 2, None));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn transient_execution_error_retries_but_lost_fence_cannot_settle(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-transient-retry").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id = approve_and_enqueue(&pool, &failed, RecoveryAction::Retry).await;
        let claim = claim_recovery_execution(&pool)
            .await
            .expect("claim query")
            .expect("claim");
        let transient = sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "temporary database transport loss",
        ));
        record_recovery_execution_error(&pool, &claim, &transient)
            .await
            .expect("schedule retry");
        let retry: (String, i32, Option<Uuid>, bool) = sqlx::query_as(
            r#"SELECT status,attempt_count,lease_generation,next_attempt_at > now()
                 FROM company_recovery_execution_outbox WHERE proposal_task_id=$1"#,
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .expect("retry row");
        assert_eq!(retry, ("pending".into(), 1, None, true));

        sqlx::query(
            "UPDATE company_recovery_execution_outbox SET next_attempt_at=now()-interval '1 second' WHERE proposal_task_id=$1",
        )
        .bind(proposal_id)
        .execute(&pool)
        .await
        .expect("advance retry clock");
        let stale_claim = claim_recovery_execution(&pool)
            .await
            .expect("reclaim query")
            .expect("reclaim");
        let replacement_generation = Uuid::new_v4();
        sqlx::query("UPDATE company_recovery_execution_outbox SET lease_generation=$2 WHERE id=$1")
            .bind(stale_claim.id)
            .bind(replacement_generation)
            .execute(&pool)
            .await
            .expect("replace fence");
        record_recovery_execution_error(&pool, &stale_claim, &transient)
            .await
            .expect("stale error recorder is harmless");
        let fenced: (String, Uuid, i32) = sqlx::query_as(
            "SELECT status,lease_generation,attempt_count FROM company_recovery_execution_outbox WHERE id=$1",
        )
        .bind(stale_claim.id)
        .fetch_one(&pool)
        .await
        .expect("fenced row");
        assert_eq!(fenced, ("executing".into(), replacement_generation, 2));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn transient_execution_retries_back_off_exponentially_from_the_durable_attempt(
        pool: sqlx::PgPool,
    ) {
        let failed = seed_failed_task(&pool, "replanner-exponential-retry").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id = approve_and_enqueue(&pool, &failed, RecoveryAction::Retry).await;
        let transient = sqlx::Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "temporary database transport loss",
        ));
        let mut delays = Vec::new();
        for _ in 0..8 {
            sqlx::query(
                "UPDATE company_recovery_execution_outbox SET next_attempt_at=now()-interval '1 second' WHERE proposal_task_id=$1",
            )
            .bind(proposal_id)
            .execute(&pool)
            .await
            .expect("advance retry clock");
            let claim = claim_recovery_execution(&pool)
                .await
                .expect("claim query")
                .expect("claim");
            record_recovery_execution_error(&pool, &claim, &transient)
                .await
                .expect("schedule retry");
            let (attempt_count, delay_seconds): (i32, f64) = sqlx::query_as(
                r#"SELECT attempt_count,
                          EXTRACT(EPOCH FROM next_attempt_at - updated_at)::float8
                     FROM company_recovery_execution_outbox WHERE proposal_task_id=$1"#,
            )
            .bind(proposal_id)
            .fetch_one(&pool)
            .await
            .expect("retry row");
            delays.push((attempt_count, delay_seconds));
        }
        assert_eq!(
            delays,
            vec![
                (1, 5.0),
                (2, 10.0),
                (3, 20.0),
                (4, 40.0),
                (5, 80.0),
                (6, 160.0),
                (7, 300.0),
                (8, 300.0),
            ],
            "the claim-counted attempt drives a doubling backoff capped at 300 s"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_outbox_status_requires_atomic_system_receipt(pool: sqlx::PgPool) {
        let failed = seed_failed_task(&pool, "replanner-terminal-receipt-guard").await;
        propose_recovery(&pool, &failed).await.expect("propose");
        let proposal_id = approve_and_enqueue(&pool, &failed, RecoveryAction::Retry).await;

        let forged = sqlx::query(
            r#"UPDATE company_recovery_execution_outbox
                  SET status='applied',applied_at=now()
                WHERE proposal_task_id=$1"#,
        )
        .bind(proposal_id)
        .execute(&pool)
        .await
        .expect_err("terminal outbox state without receipt must fail");
        assert_eq!(
            forged
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("23514")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn historical_proposal_is_backfilled_and_obsoleted_when_parent_is_terminal(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name) VALUES ('replanner-historical','Historical') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let parent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id,title,state,display_number) VALUES ($1,'Canonical parent','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed parent");
        let proposal_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks
                 (company_id,title,specification,state,display_number,parent_task_id,
                  requires_human,capability_refs)
               VALUES ($1,'Historical recovery','legacy failure evidence','open',2,$2,true,$3)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(parent_id)
        .bind(SqlxJson(
            json!([{"kind":"replanner","ref":PROPOSAL_MARKER,"role":"advisory"}]),
        ))
        .fetch_one(&pool)
        .await
        .expect("seed historical proposal");
        sqlx::query("UPDATE tasks SET state='cancelled' WHERE id=$1")
            .bind(parent_id)
            .execute(&pool)
            .await
            .expect("retire parent projection");

        replanner_tick(&pool)
            .await
            .expect("reconcile historical proposal");

        let proposal: (String, bool, Option<String>) =
            sqlx::query_as("SELECT state,requires_human,status_reason FROM tasks WHERE id=$1")
                .bind(proposal_id)
                .fetch_one(&pool)
                .await
                .expect("reconciled proposal");
        assert_eq!(proposal.0, "cancelled");
        assert!(!proposal.1);
        assert_eq!(
            proposal.2.as_deref(),
            Some("replanner:obsolete_parent_cancelled")
        );
        let events: Vec<(i64, String)> =
            sqlx::query_as("SELECT seq,event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(proposal_id)
                .fetch_all(&pool)
                .await
                .expect("backfilled lifecycle");
        assert_eq!(
            events,
            vec![
                (1, "recovery_proposal_created".into()),
                (2, "recovery_proposal_human_required".into()),
                (3, "recovery_proposal_obsolete".into()),
                (4, "recovery_proposal_terminal".into()),
            ]
        );
        let receipt: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3 AND origin='system'",
        )
        .bind(company_id)
        .bind(RECEIPT_REPLAN_PROPOSAL_OBSOLETED)
        .bind(proposal_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("obsolete receipt");
        assert_eq!(receipt, 1);

        replanner_tick(&pool)
            .await
            .expect("idempotent historical reconciliation");
        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
                .bind(proposal_id)
                .fetch_one(&pool)
                .await
                .expect("event count");
        assert_eq!(event_count, 4);
    }
}
