//! Park and resume for deferrable sensor steps (bead `hsm-airflow-primitives-nwy.1`).
//!
//! The decision layer lives in [`company_os_core::wait_condition`]; this module
//! is the effect layer that carries those decisions out against PostgreSQL.
//!
//! # The generation guard, and why the ordering matters
//!
//! `run_wait_conditions.run_generation` holds the run's `next_event_seq` as it
//! stood *after* the park event was written. Any later event advances that
//! counter, so a mismatch at evaluation time means something else touched the
//! run while it slept, and the condition is abandoned rather than re-admitting
//! work a newer owner already has.
//!
//! Two consequences the implementation depends on:
//!
//! 1. The park event is appended **before** the generation is snapshotted.
//!    Snapshotting first would record a value the park event itself
//!    immediately invalidates, and every condition would abandon on its first
//!    evaluation.
//! 2. A **reschedule appends no event**. If it did, the poller would advance
//!    the generation on every poll and abandon the condition it just
//!    rescheduled. Only park, resume, expiry, and abandonment write events.
//!
//! `worker_lease_generation` is deliberately *not* the guard: parking releases
//! the worker slot and therefore the lease, so a fresh lease on resume would
//! never match and every condition would abandon.

use chrono::{DateTime, TimeZone, Utc};
use company_os_core::wait_condition::{
    decide, evaluation_failed, OperatorReleaseArgs, PredicateArgs, PredicateVerdict, WaitCondition,
    WaitDecision, WaitPredicateKind, WaitSchedule, DEFERRED_RUN_STATUS,
};
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::run_execution_events::{
    append_guarded_tx, append_workflow_tx, AppendRunEventBody, WorkflowEventIdentity,
};

/// `event_type` for every sensor lifecycle row.
const SENSOR_EVENT_TYPE: &str = "sensor";

pub const PHASE_PARKED: &str = "sensor_parked";
pub const PHASE_RESUMED: &str = "sensor_resumed";
pub const PHASE_EXPIRED: &str = "sensor_deadline_expired";
/// An operator hold reached its deadline and the run auto-resumed. Info, not
/// an error: the deadline bounds how long work may silently sit.
pub const PHASE_HOLD_EXPIRED: &str = "operator_hold_expired";
pub const PHASE_ABANDONED: &str = "sensor_abandoned";

// This lookup deliberately stays SELECT-only. The governed SECURITY DEFINER
// transition function below takes the frame row lock and checks the expected
// status atomically; locking here would require an unnecessary table-wide
// UPDATE grant for the runtime role.
const EXPIRED_WAIT_FRAME_LOOKUP_SQL: &str = r#"SELECT id,status FROM company_workflow_frames
   WHERE company_id=$1 AND workflow_run_id=$2 AND wait_condition_id=$3
     AND status IN ('running','waiting')"#;

#[derive(Debug)]
pub enum ParkError {
    /// The run was not `running`, so there was nothing to park. Fails closed
    /// rather than forcing a run into `deferred` from an unknown state.
    RunNotRunning,
    /// The run does not exist, belongs to another company, or is owned by a
    /// different agent. Deliberately one variant: distinguishing them would
    /// tell a caller whether another tenant's run id is real.
    NotOwned,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ParkError {
    fn from(error: sqlx::Error) -> Self {
        ParkError::Db(error)
    }
}

fn to_ms(at: DateTime<Utc>) -> i64 {
    at.timestamp_millis()
}

fn from_ms(ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

/// A condition the poller has picked up, with the run it belongs to.
#[derive(Debug, Clone)]
pub struct DueCondition {
    pub id: Uuid,
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
    pub condition: WaitCondition,
}

async fn append_sensor_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    phase: &str,
    error_code: Option<&str>,
    payload: Value,
) -> Result<(), sqlx::Error> {
    let body = AppendRunEventBody {
        event_type: SENSOR_EVENT_TYPE.to_string(),
        phase: Some(phase.to_string()),
        lane: None,
        backend: None,
        model: None,
        tool_name: None,
        duration_ms: None,
        error_code: error_code.map(str::to_string),
        fallback_reason: None,
        payload: Some(payload),
    };
    let workflow = sqlx::query_as::<_, (Uuid, Uuid, String, i32)>(
        r#"SELECT id,workflow_definition_version_id,node_id,attempt
           FROM company_workflow_frames
           WHERE company_id=$1 AND workflow_run_id=$2
             AND status IN ('queued','running','waiting','settlement_pending')
           ORDER BY node_order DESC,attempt DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((frame_id, definition_version_id, node_id, attempt)) = workflow {
        append_workflow_tx(
            tx,
            run_id,
            company_id,
            task_id,
            &body,
            &WorkflowEventIdentity {
                frame_id,
                definition_version_id,
                node_id,
                attempt,
            },
        )
        .await?;
    } else {
        append_guarded_tx(tx, run_id, company_id, task_id, &body).await?;
    }
    Ok(())
}

/// Park a running run on `condition`, releasing its worker slot.
///
/// Fails closed when the run is not `running`: a run in any other state either
/// has no slot to release or is already settling.
pub async fn park_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    predicate: WaitPredicateKind,
    args: Value,
    schedule: WaitSchedule,
    deadline: DateTime<Utc>,
) -> Result<WaitCondition, ParkError> {
    let (_, condition) = park_run_with_id_tx(
        tx,
        company_id,
        run_id,
        Uuid::new_v4(),
        task_id,
        predicate,
        args,
        schedule,
        deadline,
    )
    .await?;
    Ok(condition)
}

/// Identified form used when a governed caller must bind the durable wait row
/// into another checkpoint before the park event snapshots its generation.
/// No event may be appended after this function returns and before commit.
pub(crate) async fn park_run_with_id_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    condition_id: Uuid,
    task_id: Option<Uuid>,
    predicate: WaitPredicateKind,
    args: Value,
    schedule: WaitSchedule,
    deadline: DateTime<Utc>,
) -> Result<(Uuid, WaitCondition), ParkError> {
    let moved = sqlx::query(
        r#"UPDATE agent_runs SET status=$3
           WHERE company_id=$1 AND id=$2 AND status='running'"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(DEFERRED_RUN_STATUS)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if moved != 1 {
        return Err(ParkError::RunNotRunning);
    }

    // Event first, then snapshot the generation it advanced. See module docs.
    append_sensor_event_tx(
        tx,
        company_id,
        run_id,
        task_id,
        PHASE_PARKED,
        None,
        json!({"predicate": predicate.as_str()}),
    )
    .await?;

    let generation: i64 =
        sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut **tx)
            .await?;

    let condition = WaitCondition {
        predicate,
        args: args.clone(),
        schedule: schedule.clone(),
        deadline_ms: to_ms(deadline),
        evaluation_count: 0,
        run_generation: generation,
    };

    sqlx::query(
        r#"INSERT INTO run_wait_conditions
             (id, company_id, run_id, run_generation, predicate, args, schedule,
              next_evaluation_at, deadline_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,now(),$8)"#,
    )
    .bind(condition_id)
    .bind(company_id)
    .bind(run_id)
    .bind(generation)
    .bind(predicate.as_str())
    .bind(sqlx::types::Json(args))
    .bind(sqlx::types::Json(schedule))
    .bind(deadline)
    .execute(&mut **tx)
    .await?;

    // The row above is due the instant it commits (`next_evaluation_at` is
    // `now()`), so without this the run's first evaluation waits out however
    // much of the poller's backstop happens to remain. The notify is queued
    // until this transaction commits, so a park that rolls back wakes nobody.
    //
    // A failure here is deliberately not propagated: the backstop already
    // guarantees the condition is evaluated, and aborting the park because an
    // optimization failed would turn a latency problem into a lost park.
    if let Err(error) = super::work_wake::wake_in_tx(tx, super::work_wake::WAIT_POLLER).await {
        tracing::warn!(
            target: "hsm_wait_poller",
            %run_id,
            "could not publish a poller wake for a parked condition: {error}"
        );
    }

    Ok((condition_id, condition))
}

/// Park a run on behalf of the agent that owns it.
///
/// This is the entry point a caller-facing surface must use, and the reason it
/// exists separately from [`park_run_tx`]: a company tool receives `run_id` as
/// a caller-supplied parameter, so a surface that passed it straight through
/// would let any agent park any run it can name — another agent's, or another
/// tenant's. Parking releases a worker slot, which makes that a denial-of-
/// service primitive rather than a theoretical concern.
///
/// The binding is checked here, in the same transaction as the park: the run
/// must belong to `company_id` AND be owned by `company_agent_id`. A run that
/// fails either test is indistinguishable from one that does not exist, so the
/// refusal leaks nothing about other tenants' runs.
pub async fn park_own_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    company_agent_id: Uuid,
    run_id: Uuid,
    predicate: WaitPredicateKind,
    args: Value,
    schedule: WaitSchedule,
    deadline: DateTime<Utc>,
) -> Result<WaitCondition, ParkError> {
    let task_id: Option<Option<Uuid>> = sqlx::query_scalar(
        r#"SELECT task_id FROM agent_runs
           WHERE id=$1 AND company_id=$2 AND company_agent_id=$3"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(company_agent_id)
    .fetch_optional(&mut **tx)
    .await?;
    // Not found, wrong company, and wrong owner all collapse to the same
    // refusal on purpose.
    let Some(task_id) = task_id else {
        return Err(ParkError::NotOwned);
    };
    park_run_tx(
        tx, company_id, run_id, task_id, predicate, args, schedule, deadline,
    )
    .await
}

/// Evidence snapshot of an operator hold for resume/expiry events.
///
/// `Null` for every other predicate, so the payload shape stays stable.
fn operator_hold_evidence(args: &Value) -> Value {
    match PredicateArgs::parse(WaitPredicateKind::OperatorRelease, args) {
        Ok(PredicateArgs::OperatorRelease(OperatorReleaseArgs {
            reason,
            released_by,
            released_at_ms,
        })) => json!({
            "reason": reason,
            "released_by": released_by,
            "released_at_ms": released_at_ms,
        }),
        _ => Value::Null,
    }
}

#[derive(Debug)]
pub enum ReleaseError {
    /// The run has no live operator hold to release.
    NoOperatorHold,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ReleaseError {
    fn from(error: sqlx::Error) -> Self {
        ReleaseError::Db(error)
    }
}

/// Record the operator's release on the run's live `operator_release`
/// condition and make it due immediately.
///
/// This deliberately appends NO run event: any event would advance the run
/// generation and the decision core would abandon the condition instead of
/// resuming it. The release lives inside the condition's own `args`; the
/// poller writes the `sensor_resumed` event when it re-admits the run through
/// the one existing resume door.
pub async fn release_operator_hold_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    released_by: &str,
    reason: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Uuid, ReleaseError> {
    let released: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE run_wait_conditions
           SET args = args || jsonb_build_object(
                 'released',
                 jsonb_build_object('by', $3::text, 'at_ms', $4::bigint)
                 || CASE WHEN $5::text IS NULL THEN '{}'::jsonb
                    ELSE jsonb_build_object('reason', $5::text) END),
               next_evaluation_at = now(),
               updated_at = now()
           WHERE company_id = $1 AND run_id = $2 AND predicate = $6
             AND args->'released' IS NULL
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(released_by)
    .bind(to_ms(now))
    .bind(reason)
    .bind(WaitPredicateKind::OperatorRelease.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    let Some(condition_id) = released else {
        return Err(ReleaseError::NoOperatorHold);
    };
    if let Err(error) = super::work_wake::wake_in_tx(tx, super::work_wake::WAIT_POLLER).await {
        tracing::warn!(
            target: "hsm_wait_poller",
            %run_id,
            "could not publish a poller wake for a released hold: {error}"
        );
    }
    Ok(condition_id)
}

/// Conditions whose next evaluation is due, oldest first.
///
/// Only due rows: a condition sleeping under backoff is not re-evaluated, which
/// is what keeps a broken predicate from hot-looping.
pub async fn due_conditions_tx(
    tx: &mut Transaction<'_, Postgres>,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<DueCondition>, sqlx::Error> {
    let rows: Vec<(
        Uuid,
        Uuid,
        Uuid,
        Option<Uuid>,
        i64,
        String,
        sqlx::types::Json<Value>,
        sqlx::types::Json<WaitSchedule>,
        DateTime<Utc>,
        i32,
    )> = sqlx::query_as(
        r#"SELECT c.id, c.company_id, c.run_id, r.task_id, c.run_generation,
                  c.predicate, c.args, c.schedule, c.deadline_at, c.evaluation_count
             FROM run_wait_conditions c
             JOIN agent_runs r ON r.id = c.run_id
            WHERE c.next_evaluation_at <= $1
            ORDER BY c.next_evaluation_at, c.id
            LIMIT $2
            FOR UPDATE OF c SKIP LOCKED"#,
    )
    .bind(now)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;

    Ok(rows
        .into_iter()
        .filter_map(
            |(
                id,
                company_id,
                run_id,
                task_id,
                run_generation,
                predicate,
                args,
                schedule,
                deadline_at,
                evaluation_count,
            )| {
                // An unparseable predicate cannot be evaluated. The DB check
                // constraint makes this unreachable, so skipping is the
                // fail-closed reading rather than guessing a kind.
                let predicate = WaitPredicateKind::parse(&predicate)?;
                Some(DueCondition {
                    id,
                    company_id,
                    run_id,
                    task_id,
                    condition: WaitCondition {
                        predicate,
                        args: args.0,
                        schedule: schedule.0,
                        deadline_ms: to_ms(deadline_at),
                        evaluation_count: evaluation_count.max(0) as u32,
                        run_generation,
                    },
                })
            },
        )
        .collect())
}

/// Apply one evaluation's verdict, returning what the decision core decided.
///
/// The observed generation is read inside the caller's transaction, so a run
/// that advanced between pickup and here is still caught.
pub async fn apply_verdict_tx(
    tx: &mut Transaction<'_, Postgres>,
    due: &DueCondition,
    verdict: &PredicateVerdict,
    now: DateTime<Utc>,
) -> Result<WaitDecision, sqlx::Error> {
    let observed: i64 =
        sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(due.company_id)
            .bind(due.run_id)
            .fetch_one(&mut **tx)
            .await?;

    let decision = decide(&due.condition, verdict, to_ms(now), observed);

    match &decision {
        WaitDecision::Resume => {
            delete_condition_tx(tx, due.id).await?;
            sqlx::query("UPDATE agent_runs SET status='running' WHERE company_id=$1 AND id=$2")
                .bind(due.company_id)
                .bind(due.run_id)
                .execute(&mut **tx)
                .await?;
            append_sensor_event_tx(
                tx,
                due.company_id,
                due.run_id,
                due.task_id,
                PHASE_RESUMED,
                None,
                json!({
                    "predicate": due.condition.predicate.as_str(),
                    "hold": operator_hold_evidence(&due.condition.args),
                }),
            )
            .await?;
        }
        WaitDecision::ResumeExpiredHold { info_code } => {
            delete_condition_tx(tx, due.id).await?;
            sqlx::query("UPDATE agent_runs SET status='running' WHERE company_id=$1 AND id=$2")
                .bind(due.company_id)
                .bind(due.run_id)
                .execute(&mut **tx)
                .await?;
            append_sensor_event_tx(
                tx,
                due.company_id,
                due.run_id,
                due.task_id,
                PHASE_HOLD_EXPIRED,
                None,
                json!({
                    "predicate": due.condition.predicate.as_str(),
                    "info_code": info_code,
                    "hold": operator_hold_evidence(&due.condition.args),
                }),
            )
            .await?;
        }
        WaitDecision::Reschedule {
            next_evaluation_at_ms,
            evaluation,
        } => {
            // No event here, deliberately: appending one would advance the
            // generation and abandon the condition on the next poll.
            sqlx::query(
                r#"UPDATE run_wait_conditions
                   SET next_evaluation_at=$2, evaluation_count=$3, updated_at=now()
                   WHERE id=$1"#,
            )
            .bind(due.id)
            .bind(from_ms(*next_evaluation_at_ms))
            .bind(*evaluation as i32)
            .execute(&mut **tx)
            .await?;
        }
        WaitDecision::ExpireDeadline { error_code } => {
            append_sensor_event_tx(
                tx,
                due.company_id,
                due.run_id,
                due.task_id,
                PHASE_EXPIRED,
                Some(error_code),
                json!({"predicate": due.condition.predicate.as_str()}),
            )
            .await?;
            fail_workflow_frame_for_expired_wait_tx(tx, due, error_code).await?;
            delete_condition_tx(tx, due.id).await?;
            sqlx::query(
                "UPDATE agent_runs SET status='error', finished_at=now() WHERE company_id=$1 AND id=$2",
            )
            .bind(due.company_id)
            .bind(due.run_id)
            .execute(&mut **tx)
            .await?;
        }
        WaitDecision::Abandon { error_code } => {
            // The run moved on without us. Drop the condition and touch
            // nothing else: a newer owner holds the run.
            delete_condition_tx(tx, due.id).await?;
            append_sensor_event_tx(
                tx,
                due.company_id,
                due.run_id,
                due.task_id,
                PHASE_ABANDONED,
                Some(error_code),
                json!({"predicate": due.condition.predicate.as_str()}),
            )
            .await?;
        }
    }

    Ok(decision)
}

async fn fail_workflow_frame_for_expired_wait_tx(
    tx: &mut Transaction<'_, Postgres>,
    due: &DueCondition,
    error_code: &str,
) -> Result<(), sqlx::Error> {
    let frame: Option<(Uuid, String)> = sqlx::query_as(EXPIRED_WAIT_FRAME_LOOKUP_SQL)
        .bind(due.company_id)
        .bind(due.run_id)
        .bind(due.id)
        .fetch_optional(&mut **tx)
        .await?;
    let Some((frame_id, status)) = frame else {
        return Ok(());
    };
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(due.company_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT company_workflow_frame_transition(
               $1,$2,$3,'failed',$4,NULL,NULL,NULL,NULL,$5,NULL,$6
           )"#,
    )
    .bind(due.company_id)
    .bind(frame_id)
    .bind(&status)
    .bind(sqlx::types::Json(json!({
        "reason": "wait_deadline_expired",
        "error_code": error_code,
    })))
    .bind(due.id)
    .bind(sqlx::types::Json(json!({
        "wait_condition_id": due.id,
        "terminal_reconciliation": "sensor_deadline",
    })))
    .fetch_one(&mut **tx)
    .await?;
    Ok(())
}

/// Evaluate one condition against the ledger.
///
/// Arguments are validated first, so a malformed condition never reaches a
/// query. Every failure is a verdict, never an error: an evaluation that cannot
/// be performed reschedules under backoff rather than resuming the run or
/// killing the poller.
///
/// `http_probe` and `workspace_artifact` are deliberately not evaluated here.
/// Both need policy this layer does not own — egress control for the former,
/// a resolved workspace root for the latter — so they fail closed as
/// unevaluable rather than being given a permissive default.
pub async fn evaluate_condition_tx(
    tx: &mut Transaction<'_, Postgres>,
    due: &DueCondition,
) -> Result<PredicateVerdict, sqlx::Error> {
    let args = match PredicateArgs::parse(due.condition.predicate, &due.condition.args) {
        Ok(args) => args,
        Err(error) => {
            return Ok(evaluation_failed(format!(
                "invalid predicate arguments: {error}"
            )));
        }
    };

    match &args {
        PredicateArgs::TaskReachesState(wanted) => {
            let Ok(task_id) = Uuid::parse_str(&wanted.task_id) else {
                return Ok(evaluation_failed("task_id is not a uuid"));
            };
            let observed: Option<String> =
                sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
                    .bind(due.company_id)
                    .bind(task_id)
                    .fetch_optional(&mut **tx)
                    .await?;
            Ok(PredicateArgs::task_state_verdict(
                wanted,
                observed.as_deref(),
            ))
        }
        PredicateArgs::HumanApproval(wanted) => {
            // Only an APPROVED, actually-decided request counts. 'pending',
            // 'rejected' and 'expired' must all leave the run parked: a
            // rejected approval is not a reason to resume, and treating any
            // row as sufficient would release the run on the mere existence of
            // a request.
            let approvals: i64 = sqlx::query_scalar(
                r#"SELECT count(*) FROM company_approval_requests
                    WHERE company_id=$1 AND subject_id=$2 AND action_type=$3
                      AND status='approved' AND decided_at IS NOT NULL"#,
            )
            .bind(due.company_id)
            .bind(&wanted.task_id)
            .bind(&wanted.decision_kind)
            .fetch_one(&mut **tx)
            .await?;
            Ok(PredicateArgs::human_approval_verdict(approvals))
        }
        PredicateArgs::OperatorRelease(hold) => {
            // Pure over the condition's own args: the governed resume surface
            // records the release as a JSONB update on the row (never a run
            // event, which would advance the generation and abandon this very
            // condition), and due_conditions_tx re-reads args on every pickup.
            Ok(PredicateArgs::operator_release_verdict(hold))
        }
        PredicateArgs::HttpProbe(probe) => {
            // Authorization first, and it reuses the company's EXISTING web-run
            // egress allowlist rather than inventing a second policy surface.
            // A host outside it is refused before any connection is opened, so
            // a parked run can never be used to reach an unapproved endpoint.
            let Some(host) = probe.host() else {
                return Ok(evaluation_failed("probe url has no resolvable host"));
            };
            let policy: Option<Vec<String>> = sqlx::query_scalar(
                "SELECT allowed_domains FROM company_web_run_egress_policy WHERE company_id=$1",
            )
            .bind(due.company_id)
            .fetch_optional(&mut **tx)
            .await?;
            // No policy row means no consent has been configured. Deny, in
            // keeping with WebRunEgressPolicy::deny_all being the default.
            let allowed = policy.unwrap_or_default();
            if !allowed
                .iter()
                .any(|d| d.trim().trim_end_matches('.').to_ascii_lowercase() == host)
            {
                return Ok(evaluation_failed(format!(
                    "probe host {host} is not in the company egress allowlist"
                )));
            }
            // Authorized. Perform the bounded probe.
            //
            // Only the status line is consulted and the body is never read, so
            // the response is bounded by construction rather than by a size cap
            // we would have to trust an endpoint to respect. redirect(none)
            // matters for the same reason the host check does: following a
            // redirect would reach a host the allowlist never approved.
            let client = match reqwest::Client::builder()
                .timeout(std::time::Duration::from_millis(probe.timeout_ms as u64))
                .redirect(reqwest::redirect::Policy::none())
                .build()
            {
                Ok(client) => client,
                Err(error) => {
                    return Ok(evaluation_failed(format!(
                        "probe client unavailable: {error}"
                    )));
                }
            };
            match client.get(&probe.url).send().await {
                Ok(response) => {
                    let status = response.status();
                    let matched = match probe.expect_status {
                        Some(expected) => status.as_u16() == expected,
                        None => status.is_success(),
                    };
                    if matched {
                        Ok(PredicateVerdict::Satisfied)
                    } else {
                        // A wrong status is "not yet", not a broken probe: the
                        // endpoint answered, it just is not ready.
                        Ok(PredicateVerdict::Pending)
                    }
                }
                // Timeout or transport failure is an evaluation failure, so it
                // reschedules under backoff and never releases the run.
                Err(error) => Ok(evaluation_failed(format!("probe request failed: {error}"))),
            }
        }
        PredicateArgs::WorkspaceArtifact(artifact) => {
            // The declared path already passed the string-level containment
            // check in PredicateArgs::parse. That is necessary but NOT
            // sufficient: it cannot see symlinks. resolve_under_home
            // canonicalises and re-checks that the result is still under the
            // company's workspace root, so a symlink planted inside the
            // workspace cannot turn "does this artifact exist" into a probe of
            // the wider filesystem. Both checks, in that order.
            let home: Option<Option<String>> =
                sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
                    .bind(due.company_id)
                    .fetch_optional(&mut **tx)
                    .await?;
            let Some(home) = home.flatten().filter(|h| !h.trim().is_empty()) else {
                return Ok(evaluation_failed(
                    "company has no hsmii_home, so the workspace root cannot be resolved",
                ));
            };
            let home_canon =
                match super::workspace_files::canonical_home(std::path::Path::new(home.trim())) {
                    Ok(path) => path,
                    Err(error) => {
                        return Ok(evaluation_failed(format!(
                            "workspace root is not resolvable: {error}"
                        )));
                    }
                };
            match super::workspace_files::resolve_under_home(
                &home_canon,
                std::path::Path::new(&artifact.path),
            ) {
                Ok(full) => {
                    if full.exists() {
                        Ok(PredicateVerdict::Satisfied)
                    } else {
                        Ok(PredicateVerdict::Pending)
                    }
                }
                // Containment refusal is an evaluation failure, never Pending:
                // a path that escapes is a broken condition, not a condition
                // that might later hold.
                Err(error) => Ok(evaluation_failed(format!(
                    "artifact path refused by workspace containment: {error}"
                ))),
            }
        }
    }
}

/// One poller tick: pick up due conditions, evaluate each, apply the decision.
///
/// Returns the decisions made, so a supervisor can log progress. A tick is
/// bounded by `limit` and takes `FOR UPDATE SKIP LOCKED`, so several pollers
/// may run without contending.
pub async fn poll_tick(
    pool: &sqlx::PgPool,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<WaitDecision>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let due = due_conditions_tx(&mut tx, now, limit).await?;
    let mut decisions = Vec::with_capacity(due.len());
    for condition in &due {
        let verdict = evaluate_condition_tx(&mut tx, condition).await?;
        decisions.push(apply_verdict_tx(&mut tx, condition, &verdict, now).await?);
    }
    tx.commit().await?;
    Ok(decisions)
}

/// Longest the poller will sleep with no wake and nothing known to be due.
///
/// This is a backstop, not a schedule. Wakes ([`super::work_wake::WAIT_POLLER`])
/// cover newly parked conditions and [`sleep_until_next_due`] covers ones whose
/// evaluation time is already known, so reaching this bound means both of those
/// failed — which is precisely when a fixed sweep needs to happen anyway.
const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// Never sleep less than this, so a condition rescheduled a few milliseconds
/// out cannot spin the loop against the database.
const MIN_SLEEP: std::time::Duration = std::time::Duration::from_millis(250);

/// How long to wait before the next sweep, given what is already parked.
///
/// A sensor poller is timer-driven, not purely event-driven: most of its work
/// becomes due because a scheduled instant arrived, and no producer transaction
/// exists at that moment to send a wake. Sleeping to the earliest known
/// `next_evaluation_at` therefore does what a notify cannot — it makes a
/// condition due at T+9s evaluate at T+9s instead of at the next multiple of
/// the interval.
///
/// Falls back to the full backstop when the table is empty or unreadable: with
/// nothing parked there is nothing to be late for, and an unreadable table is
/// already reported by the tick that follows.
async fn sleep_until_next_due(pool: &sqlx::PgPool, now: DateTime<Utc>) -> std::time::Duration {
    let next: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT min(next_evaluation_at) FROM run_wait_conditions")
            .fetch_one(pool)
            .await
            .unwrap_or(None);
    let Some(next) = next else {
        return TICK_INTERVAL;
    };
    next.signed_duration_since(now)
        .to_std()
        .unwrap_or(std::time::Duration::ZERO)
        .clamp(MIN_SLEEP, TICK_INTERVAL)
}

/// Most conditions one tick will handle, so a backlog cannot make a single
/// transaction unbounded.
const TICK_LIMIT: i64 = 64;

fn wait_poller_enabled() -> bool {
    std::env::var("HSM_WAIT_POLLER")
        .map(|v| v.trim() != "0")
        .unwrap_or(true)
}

/// Run the sensor poller as a supervised background worker.
///
/// A tick that fails is recorded and retried on the next interval rather than
/// killing the loop: a parked run whose predicate is temporarily unevaluable
/// must not be stranded because the poller died.
pub fn start_wait_poller(pool: sqlx::PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !wait_poller_enabled() {
        tracing::info!(target: "hsm_wait_poller", "sensor poller disabled via HSM_WAIT_POLLER=0");
        return None;
    }
    // Derived from the wake target, as in every other converted loop, so the
    // supervisor name and the channel the listener routes to cannot drift.
    const NAME: &str = super::work_wake::WAIT_POLLER.worker();
    Some(super::worker_supervisor::spawn_supervised_loop(
        NAME,
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    let tick_succeeded = match poll_tick(&pool, Utc::now(), TICK_LIMIT).await {
                        Ok(decisions) => {
                            super::worker_supervisor::heartbeat(NAME);
                            if !decisions.is_empty() {
                                tracing::debug!(
                                    target: "hsm_wait_poller",
                                    decided = decisions.len(),
                                    "sensor poller tick"
                                );
                            }
                            true
                        }
                        Err(error) => {
                            super::worker_supervisor::tick_failed(NAME, "wait_poller_tick_failed");
                            tracing::warn!(target: "hsm_wait_poller", "sensor poller tick failed: {error}");
                            false
                        }
                    };
                    // A failed tick advances no `next_evaluation_at`, so the
                    // earliest due time stays in the past and the
                    // deadline-derived sleep would collapse to `MIN_SLEEP` —
                    // retrying four times a second against whatever just
                    // failed. Failure keeps the flat interval the loop had
                    // before deadline-aware sleeping existed.
                    let backstop = if tick_succeeded {
                        sleep_until_next_due(&pool, Utc::now()).await
                    } else {
                        TICK_INTERVAL
                    };
                    super::worker_supervisor::wait_for_work(NAME, backstop).await;
                }
            }
        },
    ))
}

async fn delete_condition_tx(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM run_wait_conditions WHERE id=$1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;

// ── Caller-facing route ──────────────────────────────────────────────────────

/// Body for `POST /api/company/companies/:company_id/agent-runs/:run_id/park`.
///
/// Note what is **absent**: any notion of who is asking. The acting agent is
/// resolved from the verified principal, never accepted from the body, because
/// accepting it would reintroduce exactly the forgery [`park_own_run_tx`]
/// exists to prevent.
#[derive(serde::Deserialize)]
pub struct ParkRunBody {
    pub predicate: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub schedule: Option<WaitSchedule>,
    /// Absolute epoch-ms deadline. Mandatory, and bounded by the decision core.
    pub deadline_ms: i64,
}

async fn post_park_run(
    axum::extract::State(st): axum::extract::State<crate::console::ConsoleState>,
    axum::extract::Path((company_id, run_id)): axum::extract::Path<(Uuid, Uuid)>,
    headers: axum::http::HeaderMap,
    axum::Extension(admission): axum::Extension<super::http_api::VerifiedMutationAdmission>,
    axum::Json(body): axum::Json<ParkRunBody>,
) -> Result<axum::Json<Value>, (axum::http::StatusCode, axum::Json<Value>)> {
    use axum::http::StatusCode;
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;

    let Some(predicate) = WaitPredicateKind::parse(&body.predicate) else {
        return Err((
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "unknown wait predicate"})),
        ));
    };
    let deadline = Utc
        .timestamp_millis_opt(body.deadline_ms)
        .single()
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({"error": "deadline_ms is not a valid timestamp"})),
            )
        })?;
    // Validate the condition through the decision core before touching the run,
    // so a malformed park cannot release a worker slot on its way to failing.
    WaitCondition::new(
        predicate.as_str(),
        body.args.clone(),
        body.schedule.clone().unwrap_or_default(),
        Some(body.deadline_ms),
        Utc::now().timestamp_millis(),
        0,
    )
    .map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": error.to_string()})),
        )
    })?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| super::db_err("park run", e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let principal = super::work_package_governance::require_company_agent_principal_tx(
        &mut tx, company_id, &headers,
    )
    .await?;
    match park_own_run_tx(
        &mut tx,
        company_id,
        principal.principal_id,
        run_id,
        predicate,
        body.args,
        body.schedule.unwrap_or_default(),
        deadline,
    )
    .await
    {
        Ok(_) => {
            tx.commit()
                .await
                .map_err(|e| super::db_err("park run", e))?;
            Ok(axum::Json(
                json!({"status": DEFERRED_RUN_STATUS, "run_id": run_id}),
            ))
        }
        // Both refusals are 404-shaped: a caller must not learn whether a run
        // it does not own exists.
        Err(ParkError::NotOwned) => Err((
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error": "run not found"})),
        )),
        Err(ParkError::RunNotRunning) => Err((
            StatusCode::CONFLICT,
            axum::Json(json!({"error": "run is not running"})),
        )),
        Err(ParkError::Db(error)) => Err(super::db_err("park run", error)),
    }
}

pub fn router() -> axum::Router<crate::console::ConsoleState> {
    axum::Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/park",
            axum::routing::post(post_park_run),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/pause",
            axum::routing::post(post_pause_run),
        )
        // NOTE: kept as literal `{company_id}`/`{run_id}` text (not axum's
        // `:name` param syntax) because `agent_runs::router()` already
        // registers `POST /api/company/companies/:company_id/agent-runs/:run_id/resume`
        // for a distinct claim/task-bound resume flow (see agent_runs.rs
        // `resume_agent_run`). Converting this to `:company_id`/`:run_id`
        // would make the path byte-identical to that route and panic at
        // startup when the two routers are merged (`Router::merge` rejects
        // overlapping method+path registrations). Making this route
        // reachable needs a cross-file decision: mount it under a distinct
        // path, or reconcile it with `resume_agent_run`.
        .route(
            "/api/company/companies/{company_id}/agent-runs/{run_id}/resume",
            axum::routing::post(post_resume_run),
        )
}

/// Default operator hold when the caller names no deadline: four hours.
const DEFAULT_HOLD_MS: i64 = 4 * 60 * 60 * 1_000;

#[derive(serde::Deserialize)]
struct PauseRunBody {
    #[serde(default)]
    reason: Option<String>,
    /// Absolute epoch-ms deadline for the hold; defaults to now + 4h and is
    /// capped by the decision core's MAX_WAIT_DEADLINE_MS (7 days).
    #[serde(default)]
    deadline_ms: Option<i64>,
}

#[derive(serde::Deserialize)]
struct ResumeRunBody {
    #[serde(default)]
    reason: Option<String>,
}

/// Shared governance for the operator hold verbs: verified mutation admission,
/// the tasks mutation-authority lock, principal-token revalidation, and the
/// Idempotency-Key registration. Mirrors the steer route, which is the
/// existing operator-verb-on-a-live-run surface.
async fn require_operator_hold_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &axum::http::HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    scope: &str,
    idempotency_payload: &Value,
) -> Result<(String, Value), (axum::http::StatusCode, axum::Json<Value>)> {
    use axum::http::StatusCode;
    super::http_api::lock_mutation_authority_tx(
        tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, auth) = super::http_api::revalidate_mutation_admission_tx(
        tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if auth.get("auth_mode").and_then(Value::as_str) != Some("principal_token") {
        return Err((
            StatusCode::UNAUTHORIZED,
            axum::Json(
                json!({"error": "pausing or resuming a run requires an authenticated principal token"}),
            ),
        ));
    }
    super::http_tasks::register_task_idempotency_tx(
        tx,
        company_id,
        headers,
        scope,
        idempotency_payload,
    )
    .await?;
    Ok((actor, auth))
}

/// Operator pause. The cooperative yield for a live worker is the next slice
/// of the design (docs/plans/2026-08-27-run-pause-resume.md §2); until it
/// lands this endpoint refuses a running worker honestly instead of recording
/// a pause request nothing will honor. An agent can already hold itself by
/// parking on `operator_release` at its own yield point, and `resume` below
/// releases such a hold.
async fn post_pause_run(
    axum::extract::State(st): axum::extract::State<crate::console::ConsoleState>,
    axum::extract::Path((company_id, run_id)): axum::extract::Path<(Uuid, Uuid)>,
    headers: axum::http::HeaderMap,
    axum::Extension(admission): axum::Extension<super::http_api::VerifiedMutationAdmission>,
    axum::Json(body): axum::Json<PauseRunBody>,
) -> Result<axum::Json<Value>, (axum::http::StatusCode, axum::Json<Value>)> {
    use axum::http::StatusCode;
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;

    // Validate the hold shape through the decision core before touching
    // anything, exactly like park: a malformed hold must not get as far as a
    // status transition.
    let now_ms = Utc::now().timestamp_millis();
    let deadline_ms = body
        .deadline_ms
        .unwrap_or(now_ms.saturating_add(DEFAULT_HOLD_MS));
    let args = match &body.reason {
        Some(reason) => json!({"reason": reason}),
        None => json!({}),
    };
    WaitCondition::new(
        WaitPredicateKind::OperatorRelease.as_str(),
        args,
        WaitSchedule::default(),
        Some(deadline_ms),
        now_ms,
        0,
    )
    .map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": error.to_string()})),
        )
    })?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| super::db_err("pause run", e))?;
    let (actor, _auth) = require_operator_hold_authority_tx(
        &mut tx,
        company_id,
        &headers,
        &admission,
        "agent_run_pause",
        &json!({"run_id": run_id, "deadline_ms": deadline_ms}),
    )
    .await?;

    let run_status: Option<String> =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| super::db_err("pause run", e))?;
    let (status, refusal) = match run_status.as_deref() {
        None => (StatusCode::NOT_FOUND, json!({"error": "run not found"})),
        Some(DEFERRED_RUN_STATUS) => (
            StatusCode::CONFLICT,
            json!({"error": "run is already parked"}),
        ),
        Some(status) if status != "running" => (
            StatusCode::CONFLICT,
            json!({"error": "run is not running", "status": status}),
        ),
        // The cooperative yield is not implemented yet. Refuse rather than
        // record a request nothing consumes: a pause_requested row that never
        // parks would be a receipt for an action that did not happen.
        Some(_) => (
            StatusCode::CONFLICT,
            json!({
                "error": "pause_pending_worker_yield",
                "detail": "this run's worker cannot yield mid-flight yet; the cooperative \
            yield is the next slice of docs/plans/2026-08-27-run-pause-resume.md. Use steer to \
            redirect the run, task cancel to stop it, or have the agent park itself on the \
            operator_release predicate at its own yield point.",
                "worker_live": super::run_steer::is_live(run_id),
            }),
        ),
    };
    // This endpoint has no successful mutation until cooperative yield lands.
    // Roll back its authority/idempotency transaction, then retain reason-coded
    // refusal evidence separately; failure to write evidence must never turn a
    // safe refusal into a successful control action.
    tx.rollback()
        .await
        .map_err(|e| super::db_err("pause run refusal rollback", e))?;
    super::http_worker::record_governance_refusal(
        &st,
        company_id,
        &actor,
        "agent_run_pause_refused",
        "agent_run",
        run_id.to_string(),
        status,
        &refusal,
    )
    .await;
    Err((status, axum::Json(refusal)))
}

/// Operator resume: release the run's live `operator_release` hold. The
/// release is recorded on the condition row (never as a run event — see
/// [`release_operator_hold_tx`]) and the poller re-admits the run through the
/// one existing resume door moments later.
async fn post_resume_run(
    axum::extract::State(st): axum::extract::State<crate::console::ConsoleState>,
    axum::extract::Path((company_id, run_id)): axum::extract::Path<(Uuid, Uuid)>,
    headers: axum::http::HeaderMap,
    axum::Extension(admission): axum::Extension<super::http_api::VerifiedMutationAdmission>,
    axum::Json(body): axum::Json<ResumeRunBody>,
) -> Result<axum::Json<Value>, (axum::http::StatusCode, axum::Json<Value>)> {
    use axum::http::StatusCode;
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    super::verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| super::db_err("resume run", e))?;
    let (actor, auth) = require_operator_hold_authority_tx(
        &mut tx,
        company_id,
        &headers,
        &admission,
        "agent_run_resume",
        &json!({"run_id": run_id}),
    )
    .await?;

    match release_operator_hold_tx(
        &mut tx,
        company_id,
        run_id,
        &actor,
        body.reason.as_deref(),
        Utc::now(),
    )
    .await
    {
        Ok(condition_id) => {
            // The governance receipt commits atomically with the release, so
            // an operator resume can never happen unreceipted. The run-ledger
            // evidence (sensor_resumed with the hold payload) follows when the
            // poller re-admits the run.
            super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                "agent_run.resume",
                "agent_run",
                &run_id.to_string(),
                json!({
                    "condition_id": condition_id,
                    "reason": body.reason,
                }),
                &auth,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|e| super::db_err("resume run", e))?;
            Ok(axum::Json(json!({
                "status": "release_recorded",
                "run_id": run_id,
                "condition_id": condition_id,
                "detail": "the wait poller re-admits the run on its next evaluation",
            })))
        }
        Err(ReleaseError::NoOperatorHold) => Err((
            StatusCode::CONFLICT,
            axum::Json(json!({"error": "run has no operator hold to release"})),
        )),
        Err(ReleaseError::Db(error)) => Err(super::db_err("resume run", error)),
    }
}
