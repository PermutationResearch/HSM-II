//! Canonical task-admission policy for every execution entry point.
//!
//! Coordination, presence, assignment, or a high scheduler score never grant
//! execution authority. Admission is a transaction over the Company OS task
//! row and its dependency rows.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, Postgres, Transaction};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// SQL predicate for a task alias `t`. Keep every frontier/dispatcher query on
/// this exact gate; transactional mutation paths additionally lock the rows.
pub const FRONTIER_DEPENDENCY_GATE_SQL: &str = r#"
    (t.blocked_by_task_id IS NULL OR EXISTS (
        SELECT 1 FROM tasks bt
        WHERE bt.id = t.blocked_by_task_id
          AND bt.company_id = t.company_id
          AND bt.state IN ('done', 'closed', 'cancelled')
    ))
    AND NOT EXISTS (
        SELECT 1 FROM task_dependencies d
        JOIN tasks dt
          ON dt.id = d.depends_on_task_id
         AND dt.company_id = d.company_id
        WHERE d.company_id = t.company_id
          AND d.task_id = t.id
          AND dt.state NOT IN ('done', 'closed', 'cancelled')
    )
"#;

/// Exact external-claim prerequisite shared by advisory execution frontiers
/// and the transactional admission check. Alias `t` must identify the task.
/// The sealed predicate exposes only a boolean so the cross-tenant scheduler
/// can evaluate the gate without receiving raw RLS-protected outbox rows.
pub const EXTERNAL_CLAIM_SETTLED_GATE_SQL: &str =
    "company_task_external_claims_settled(t.company_id,t.id)";

/// Effective operator override per task. This is the canonical derivation used
/// by both admission enforcement and operator projections.
pub const EFFECTIVE_OPERATOR_OVERRIDE_SQL: &str = r#"SELECT DISTINCT ON (o.task_id)
                  o.id, o.task_id, o.action, o.reason, o.actor, o.receipt_id,
                  o.ledger_sequence, o.created_at
             FROM company_flywheel_admission_overrides o
            WHERE o.company_id = $1
              AND o.action IN ('hold','release')
              AND NOT EXISTS (
                    SELECT 1 FROM company_flywheel_admission_overrides r
                     WHERE r.company_id = o.company_id AND r.supersedes_id = o.id)
            ORDER BY o.task_id, o.ledger_sequence DESC"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAdmissionKind {
    Fresh,
    Renewal,
}

/// Checkout admission plus the time spent acquiring its canonical task lock
/// scope. Policy queries run after `lock_wait` has stopped.
#[derive(Debug, PartialEq, Eq)]
pub struct ObservedTaskAdmission {
    pub admission: Result<TaskAdmissionKind, TaskAdmissionRefusal>,
    pub lock_wait: Duration,
}

impl TaskAdmissionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Renewal => "renewal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAdmissionRefusal {
    NotFound,
    StateNotOpen,
    RequiresHuman,
    DependencyBlocked,
    CheckedOut,
    RunningExecution,
    OperatorHeld,
    ExternalClaimUnsettled,
    /// The step's declared trigger rule says this task must not run given how
    /// its predecessors settled.
    ///
    /// Distinct from [`Self::DependencyBlocked`] on purpose: blocked means "not
    /// yet, ask again", skipped means "never, stop asking". A poller that
    /// cannot tell them apart re-queues a task forever.
    TriggerRuleSkipped,
    /// Operating rule "adversarial-client spiral": another task for the same
    /// customer failed. Only an operator `release` override on this task
    /// admits it; see `docs/company-os/OPERATING_RULES.md`.
    CounterpartyFailureHistory,
    /// Operating rule "split staffing": the requested agent already holds the
    /// company's per-agent limit of live task leases.
    AgentAtTaskLimit,
}

impl TaskAdmissionRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "task_not_found",
            Self::StateNotOpen => "task_state_not_open",
            Self::RequiresHuman => "requires_human",
            Self::DependencyBlocked => "dependency_blocked",
            Self::CheckedOut => "active_checkout",
            Self::RunningExecution => "running_execution",
            Self::OperatorHeld => "operator_held",
            Self::ExternalClaimUnsettled => "external_claim_unsettled",
            Self::TriggerRuleSkipped => "trigger_rule_skipped",
            Self::CounterpartyFailureHistory => "counterparty_failure_history",
            Self::AgentAtTaskLimit => "agent_at_task_limit",
        }
    }

    /// Whether re-asking later could ever change this answer.
    ///
    /// The skip decision is derived from predecessors that have already
    /// settled, so it is stable; every other refusal here describes a state
    /// that can still move.
    #[must_use]
    pub fn is_terminal_for_this_step(self) -> bool {
        matches!(self, Self::TriggerRuleSkipped)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdmissionPurpose {
    Readiness,
    Execution,
}

#[derive(FromRow)]
struct AdmissionTaskRow {
    state: String,
    requires_human: bool,
    checked_out_by: Option<String>,
    checked_out_until: Option<DateTime<Utc>>,
    step_policy: serde_json::Value,
}

/// How each predecessor of a task settled, for trigger-rule evaluation.
///
/// A task reaches `done` whether its work succeeded or its run errored and was
/// closed out, so the terminal run status has to participate — see
/// [`crate::step_policy::derive_outcome`].
const PREDECESSOR_OUTCOME_SQL: &str = r#"
    WITH predecessors(id) AS (
        SELECT t.blocked_by_task_id
          FROM tasks t
         WHERE t.id = $1 AND t.company_id = $2 AND t.blocked_by_task_id IS NOT NULL
        UNION
        SELECT d.depends_on_task_id
          FROM task_dependencies d
         WHERE d.task_id = $1 AND d.company_id = $2
    )
    SELECT p.state,
           (SELECT r.status
              FROM agent_runs r
             WHERE r.company_id = $2
               AND r.task_id = p.id
               AND r.status IN ('success', 'error', 'cancelled', 'waiting')
             ORDER BY r.finished_at DESC NULLS LAST
             LIMIT 1) AS terminal_run_status
      FROM predecessors pre
      JOIN tasks p ON p.id = pre.id AND p.company_id = $2
"#;

#[derive(FromRow)]
struct PredecessorRow {
    state: String,
    terminal_run_status: Option<String>,
}

const ADMISSION_TASK_LOCK_SCOPE_SQL: &str = r#"
    WITH admission_scope(id) AS (
        SELECT current_task.id
          FROM tasks current_task
         WHERE current_task.id=ANY($1) AND current_task.company_id=$2
        UNION
        SELECT current_task.blocked_by_task_id
          FROM tasks current_task
         WHERE current_task.id=ANY($1)
           AND current_task.company_id=$2
           AND current_task.blocked_by_task_id IS NOT NULL
        UNION
        SELECT dependency.depends_on_task_id
          FROM task_dependencies dependency
         WHERE dependency.task_id=ANY($1) AND dependency.company_id=$2
    )
    SELECT task.id
      FROM tasks task
      JOIN admission_scope scope ON scope.id=task.id
     WHERE task.company_id=$2
     ORDER BY task.id
     FOR UPDATE OF task
"#;

/// Acquire the canonical task/predecessor lock scope before any caller takes a
/// task-row lock. Callers that need task state before admission must invoke
/// this first; the admission check itself is safely reentrant in the same
/// transaction.
pub async fn lock_task_admission_scope_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let locked_ids = lock_task_admission_scopes_tx(tx, company_id, &[task_id]).await?;
    Ok(locked_ids.binary_search(&task_id).is_ok())
}

/// Lock the union of canonical scopes once, in the same UUID order as single-task admission.
/// Use this before adding edges whose prerequisite tasks already exist.
pub async fn lock_task_admission_scopes_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_ids: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(ADMISSION_TASK_LOCK_SCOPE_SQL)
        .bind(task_ids)
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await
}

/// Lock and evaluate a checkout admission. The task and every predecessor are
/// locked in one order so completion and admission serialize deterministically.
pub async fn check_checkout_admission_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    check_checkout_admission_observed_tx(tx, company_id, task_id, requested_agent)
        .await
        .map(|observed| observed.admission)
}

/// Checkout admission with exact `FOR UPDATE` lock-wait observation.
pub async fn check_checkout_admission_observed_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
) -> Result<ObservedTaskAdmission, sqlx::Error> {
    let lock_started = Instant::now();
    let locked = lock_task_admission_scope_tx(tx, company_id, task_id).await?;
    let lock_wait = lock_started.elapsed();
    if !locked {
        return Ok(ObservedTaskAdmission {
            admission: Err(TaskAdmissionRefusal::NotFound),
            lock_wait,
        });
    }
    let admission = check_task_admission_after_lock_tx(
        tx,
        company_id,
        task_id,
        requested_agent,
        AdmissionPurpose::Execution,
    )
    .await?;
    Ok(ObservedTaskAdmission {
        admission,
        lock_wait,
    })
}

/// Lock and evaluate whether a task is ready for advisory selection or for
/// preparing a server-owned external claim. Readiness does not grant execution
/// authority and therefore does not require that claim to have settled yet.
pub async fn check_task_readiness_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    check_task_admission_tx(
        tx,
        company_id,
        task_id,
        requested_agent,
        AdmissionPurpose::Readiness,
    )
    .await
}

async fn check_task_admission_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
    purpose: AdmissionPurpose,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    // Acquire the current task and every predecessor across both dependency
    // representations in one UUID order. Using one exclusive lock set avoids
    // current-task lock upgrades and opposing mixed-edge cycles while keeping
    // all task locks ahead of the operator-hold ledger.
    if !lock_task_admission_scope_tx(tx, company_id, task_id).await? {
        return Ok(Err(TaskAdmissionRefusal::NotFound));
    }
    check_task_admission_after_lock_tx(tx, company_id, task_id, requested_agent, purpose).await
}

async fn check_task_admission_after_lock_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
    purpose: AdmissionPurpose,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    let task = sqlx::query_as::<_, AdmissionTaskRow>(
        r#"SELECT state, requires_human, checked_out_by, checked_out_until, step_policy
             FROM tasks
            WHERE id=$1 AND company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(task) = task else {
        return Ok(Err(TaskAdmissionRefusal::NotFound));
    };

    let override_sql = format!(
        "SELECT action FROM ({EFFECTIVE_OPERATOR_OVERRIDE_SQL}) effective WHERE task_id=$2"
    );
    let operator_override: Option<String> = sqlx::query_scalar(&override_sql)
        .bind(company_id)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await?;
    if operator_override.as_deref() == Some("hold") {
        return Ok(Err(TaskAdmissionRefusal::OperatorHeld));
    }
    let operator_released = operator_override.as_deref() == Some("release");

    if task.requires_human {
        return Ok(Err(TaskAdmissionRefusal::RequiresHuman));
    }

    let now = Utc::now();
    let active_checkout = task
        .checked_out_until
        .is_some_and(|expires_at| expires_at > now);
    let same_agent = task
        .checked_out_by
        .as_deref()
        .is_some_and(|owner| owner.trim().eq_ignore_ascii_case(requested_agent.trim()));
    let kind = match task.state.as_str() {
        "open" => {
            if active_checkout && !same_agent {
                return Ok(Err(TaskAdmissionRefusal::CheckedOut));
            }
            TaskAdmissionKind::Fresh
        }
        "in_progress" if active_checkout && same_agent => TaskAdmissionKind::Renewal,
        _ => return Ok(Err(TaskAdmissionRefusal::StateNotOpen)),
    };

    let dependency_sql = format!(
        "SELECT ({FRONTIER_DEPENDENCY_GATE_SQL}) FROM tasks t WHERE t.id=$1 AND t.company_id=$2"
    );
    let dependency_ready: bool = sqlx::query_scalar(&dependency_sql)
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await?;
    if !dependency_ready {
        return Ok(Err(TaskAdmissionRefusal::DependencyBlocked));
    }

    // Declarative trigger rule (bead hsm-airflow-primitives-nwy.5). The gate
    // above is exactly `all_done`, which is also the policy default, so a task
    // that declares nothing takes the same path it always has — the query
    // below only runs for a task that opted into a stricter rule.
    let policy: crate::step_policy::StepPolicy =
        serde_json::from_value(task.step_policy).unwrap_or_default();
    if policy.trigger_rule != crate::step_policy::TriggerRule::AllDone {
        let predecessors = sqlx::query_as::<_, PredecessorRow>(PREDECESSOR_OUTCOME_SQL)
            .bind(task_id)
            .bind(company_id)
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .map(|row| {
                crate::step_policy::derive_outcome(&row.state, row.terminal_run_status.as_deref())
            })
            .collect::<Vec<_>>();
        match policy.trigger_rule.evaluate(&predecessors) {
            crate::step_policy::GateDecision::Admit => {}
            crate::step_policy::GateDecision::Hold => {
                return Ok(Err(TaskAdmissionRefusal::DependencyBlocked));
            }
            crate::step_policy::GateDecision::Skip => {
                return Ok(Err(TaskAdmissionRefusal::TriggerRuleSkipped));
            }
        }
    }

    if kind == TaskAdmissionKind::Fresh {
        // Operating rule "adversarial-client spiral". A renewal keeps the
        // lease it was already granted; a fresh start checks the customer's
        // record every time.
        if !operator_released
            && crate::operating_rules::counterparty_failure_history_tx(tx, company_id, task_id)
                .await?
                .is_some()
        {
            return Ok(Err(TaskAdmissionRefusal::CounterpartyFailureHistory));
        }
        let running: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM agent_runs
                 WHERE company_id=$1 AND task_id=$2 AND status='running'
               )"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut **tx)
        .await?;
        if running {
            return Ok(Err(TaskAdmissionRefusal::RunningExecution));
        }
    }

    if purpose == AdmissionPurpose::Execution && kind == TaskAdmissionKind::Fresh {
        // Operating rule "split staffing". Readiness is advisory and may name
        // a fallback actor, so only an execution checkout is counted.
        let limit =
            crate::operating_rules::lock_max_active_tasks_per_agent_tx(tx, company_id).await?;
        let held = crate::operating_rules::agent_live_lease_count_tx(
            tx,
            company_id,
            task_id,
            requested_agent,
        )
        .await?;
        if held >= i64::from(limit) {
            return Ok(Err(TaskAdmissionRefusal::AgentAtTaskLimit));
        }
    }

    if purpose == AdmissionPurpose::Execution {
        // A task may be linked and selected before its server-owned claim
        // settles, but it cannot execute until every exact link observes the
        // latest exact claim as definitively applied. Reconciliation mutates
        // external_observation on the operation, so that is the authoritative
        // observation rather than an attempt-result join.
        let claim_gate_sql = format!(
            "SELECT ({EXTERNAL_CLAIM_SETTLED_GATE_SQL}) FROM tasks t WHERE t.company_id=$1 AND t.id=$2"
        );
        let external_claims_settled: bool = sqlx::query_scalar(&claim_gate_sql)
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut **tx)
            .await?;
        if !external_claims_settled {
            return Ok(Err(TaskAdmissionRefusal::ExternalClaimUnsettled));
        }
    }

    Ok(Ok(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    mod claim_operation_fixture;
    mod historical_claim_ordering_tests;
    mod mixed_dependency_deadlock_tests;
    mod operating_rules_tests;

    use claim_operation_fixture::insert_claim_operation;

    async fn seed_company_and_tasks(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'predecessor','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let successor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'successor','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, predecessor, successor)
    }

    async fn record_operator_override(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        action: &str,
        supersedes_id: Option<Uuid>,
    ) -> Uuid {
        let receipt_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,'operator','authored_admission_override_applied','task',$2,'{}','info','system')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query_scalar(
            r#"INSERT INTO company_flywheel_admission_overrides(
                   company_id,task_id,action,supersedes_id,reason,actor,receipt_id
               ) VALUES($1,$2,$3,$4,'operator decision under test','operator',$5)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(action)
        .bind(supersedes_id)
        .bind(receipt_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn link_task(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, bead_id: &str) {
        sqlx::query(
            r#"INSERT INTO bead_task_correlations(
                   company_id,bead_id,task_id,phase,provenance,created_by
               ) VALUES($1,$2,$3,'linked','test','test')"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn execution_admission(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
    ) -> Result<TaskAdmissionKind, TaskAdmissionRefusal> {
        let mut tx = pool.begin().await.unwrap();
        let result = check_checkout_admission_tx(&mut tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        result
    }

    async fn readiness_admission(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
    ) -> Result<TaskAdmissionKind, TaskAdmissionRefusal> {
        let mut tx = pool.begin().await.unwrap();
        let result = check_task_readiness_tx(&mut tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        result
    }

    // ── Declarative trigger rules (bead hsm-airflow-primitives-nwy.5) ────────

    /// Links `successor` behind `predecessor` and settles the predecessor to
    /// `state`, optionally with a terminal run of `run_status`.
    async fn settle_predecessor(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        predecessor: Uuid,
        successor: Uuid,
        state: &str,
        run_status: Option<&str>,
    ) {
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id) VALUES($1,$2,$3)",
        )
        .bind(company_id)
        .bind(successor)
        .bind(predecessor)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("UPDATE tasks SET state=$3 WHERE id=$2 AND company_id=$1")
            .bind(company_id)
            .bind(predecessor)
            .bind(state)
            .execute(pool)
            .await
            .unwrap();
        if let Some(status) = run_status {
            sqlx::query(
                r#"INSERT INTO agent_runs(company_id,task_id,status,finished_at)
                   VALUES($1,$2,$3,now())"#,
            )
            .bind(company_id)
            .bind(predecessor)
            .bind(status)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    async fn set_trigger_rule(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, rule: &str) {
        sqlx::query("UPDATE tasks SET step_policy=$3::jsonb WHERE id=$2 AND company_id=$1")
            .bind(company_id)
            .bind(task_id)
            .bind(format!(r#"{{"trigger_rule":"{rule}"}}"#))
            .execute(pool)
            .await
            .unwrap();
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_task_declaring_no_policy_keeps_todays_all_done_behaviour(pool: sqlx::PgPool) {
        // The compatibility guarantee: adopting the policy column changes
        // nothing until a step opts in. A predecessor whose run ERRORED but
        // whose task was closed out still releases its successor, exactly as
        // FRONTIER_DEPENDENCY_GATE_SQL does today.
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-default-all-done").await;
        settle_predecessor(
            &pool,
            company_id,
            predecessor,
            successor,
            "done",
            Some("error"),
        )
        .await;

        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Ok(TaskAdmissionKind::Fresh),
            "an unset policy must not tighten the gate"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn all_success_skips_a_successor_whose_predecessor_failed(pool: sqlx::PgPool) {
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-all-success-failed").await;
        settle_predecessor(
            &pool,
            company_id,
            predecessor,
            successor,
            "done",
            Some("error"),
        )
        .await;
        set_trigger_rule(&pool, company_id, successor, "all_success").await;

        let refusal = readiness_admission(&pool, company_id, successor)
            .await
            .expect_err("all_success must not admit after a failed predecessor");
        assert_eq!(refusal, TaskAdmissionRefusal::TriggerRuleSkipped);
        // Skipped is not blocked: a poller must stop re-queueing this step.
        assert_eq!(refusal.code(), "trigger_rule_skipped");
        assert!(refusal.is_terminal_for_this_step());
        assert!(!TaskAdmissionRefusal::DependencyBlocked.is_terminal_for_this_step());
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn none_failed_tolerates_a_cancelled_predecessor_but_not_a_failed_one(
        pool: sqlx::PgPool,
    ) {
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-none-failed-cancelled").await;
        settle_predecessor(&pool, company_id, predecessor, successor, "cancelled", None).await;
        set_trigger_rule(&pool, company_id, successor, "none_failed").await;

        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Ok(TaskAdmissionKind::Fresh),
            "cancelled is tolerated by none_failed"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn one_failed_admits_the_compensation_step_only_after_a_failure(pool: sqlx::PgPool) {
        // The repair rule, in both directions: it fires on a failed
        // predecessor and stays shut when everything succeeded.
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-one-failed-fires").await;
        settle_predecessor(
            &pool,
            company_id,
            predecessor,
            successor,
            "done",
            Some("error"),
        )
        .await;
        set_trigger_rule(&pool, company_id, successor, "one_failed").await;
        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Ok(TaskAdmissionKind::Fresh)
        );

        let (clean_company, clean_pred, clean_succ) =
            seed_company_and_tasks(&pool, "trigger-one-failed-quiet").await;
        settle_predecessor(
            &pool,
            clean_company,
            clean_pred,
            clean_succ,
            "done",
            Some("success"),
        )
        .await;
        set_trigger_rule(&pool, clean_company, clean_succ, "one_failed").await;
        assert_eq!(
            readiness_admission(&pool, clean_company, clean_succ).await,
            Err(TaskAdmissionRefusal::TriggerRuleSkipped),
            "no failure means the compensation step must not run"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_execution_path_enforces_the_trigger_rule_too(pool: sqlx::PgPool) {
        // Both public entry points delegate to check_task_admission_tx, which is
        // where the trigger rule is evaluated — but only the READINESS path was
        // covered. The EXECUTION path is the one auto_dispatch uses
        // (check_checkout_admission_tx), so a refactor that let checkout reach
        // the dependency gate without the rule would dispatch a step its own
        // policy says to skip, and every existing trigger test would still pass.
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-execution-path").await;
        settle_predecessor(
            &pool,
            company_id,
            predecessor,
            successor,
            "done",
            Some("error"),
        )
        .await;
        set_trigger_rule(&pool, company_id, successor, "all_success").await;

        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Err(TaskAdmissionRefusal::TriggerRuleSkipped),
            "readiness must refuse"
        );
        assert_eq!(
            execution_admission(&pool, company_id, successor).await,
            Err(TaskAdmissionRefusal::TriggerRuleSkipped),
            "execution must refuse identically — this is the auto_dispatch path"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_default_rule_still_admits_through_both_paths(pool: sqlx::PgPool) {
        // The compatibility half, so the test above cannot pass by refusing
        // everything: the SAME failed predecessor under the default all_done
        // rule admits on both paths, exactly as the frontier gate does today.
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-default-both-paths").await;
        settle_predecessor(
            &pool,
            company_id,
            predecessor,
            successor,
            "done",
            Some("error"),
        )
        .await;

        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Ok(TaskAdmissionKind::Fresh)
        );
        assert_eq!(
            execution_admission(&pool, company_id, successor).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn the_trigger_rule_sees_blocked_by_predecessors_too(pool: sqlx::PgPool) {
        // Company OS carries dependencies in TWO representations, and
        // FRONTIER_DEPENDENCY_GATE_SQL checks both. A trigger rule that only
        // looked at task_dependencies would silently admit a step whose
        // blocked_by predecessor failed — the stricter rule would be a no-op
        // exactly where it matters.
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-blocked-by-edge").await;
        sqlx::query("UPDATE tasks SET blocked_by_task_id=$3 WHERE id=$2 AND company_id=$1")
            .bind(company_id)
            .bind(successor)
            .bind(predecessor)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET state='done' WHERE id=$2 AND company_id=$1")
            .bind(company_id)
            .bind(predecessor)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            r#"INSERT INTO agent_runs(company_id,task_id,status,finished_at)
               VALUES($1,$2,'error',now())"#,
        )
        .bind(company_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        set_trigger_rule(&pool, company_id, successor, "all_success").await;

        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Err(TaskAdmissionRefusal::TriggerRuleSkipped),
            "a failed blocked_by predecessor must skip an all_success step"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_malformed_policy_document_falls_back_to_the_default_rule(pool: sqlx::PgPool) {
        // A policy blob is data written by many writers. An unparseable one
        // must not wedge admission or silently tighten it — it degrades to
        // today's behaviour.
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "trigger-malformed-policy").await;
        settle_predecessor(&pool, company_id, predecessor, successor, "done", None).await;
        sqlx::query(
            r#"UPDATE tasks SET step_policy='{"trigger_rule":"not_a_rule"}'::jsonb
               WHERE id=$2 AND company_id=$1"#,
        )
        .bind(company_id)
        .bind(successor)
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(
            readiness_admission(&pool, company_id, successor).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn linked_task_is_ready_before_claim_settles_but_cannot_execute(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-linked-without-claim").await;
        link_task(&pool, company_id, task_id, "hsm-linked-without-claim").await;

        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::ExternalClaimUnsettled)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn unsettled_or_inconsistent_claim_evidence_refuses_execution(pool: sqlx::PgPool) {
        let cases = [
            (
                "admission-claim-prepared",
                "hsm-claim-prepared",
                "prepared",
                None,
                None,
                Some("prepared"),
            ),
            (
                "admission-claim-nondefinitive",
                "hsm-claim-nondefinitive",
                "reconciliation_required",
                Some("lost_success"),
                Some("in_progress"),
                Some("reconciled_applied"),
            ),
            (
                "admission-claim-wrong-observation",
                "hsm-claim-wrong-observation",
                "applied",
                Some("ambiguous"),
                Some("in_progress"),
                Some("applied"),
            ),
            (
                "admission-claim-wrong-status",
                "hsm-claim-wrong-status",
                "applied",
                Some("applied"),
                Some("open"),
                Some("applied"),
            ),
            (
                "admission-claim-wrong-event",
                "hsm-claim-wrong-event",
                "applied",
                Some("applied"),
                Some("in_progress"),
                Some("executing"),
            ),
        ];
        for (slug, bead_id, status, classification, external_status, event_kind) in cases {
            let (company_id, _, task_id) = seed_company_and_tasks(&pool, slug).await;
            link_task(&pool, company_id, task_id, bead_id).await;
            insert_claim_operation(
                &pool,
                company_id,
                task_id,
                bead_id,
                status,
                classification,
                external_status,
                event_kind,
            )
            .await;

            assert_eq!(
                execution_admission(&pool, company_id, task_id).await,
                Err(TaskAdmissionRefusal::ExternalClaimUnsettled),
                "case {slug} must refuse execution"
            );
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn applied_in_progress_claim_with_applied_event_admits(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-applied-claim").await;
        let bead_id = "hsm-applied-claim";
        link_task(&pool, company_id, task_id, bead_id).await;
        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            bead_id,
            "applied",
            Some("applied"),
            Some("in_progress"),
            Some("applied"),
        )
        .await;

        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn lost_success_with_reconciled_applied_event_admits(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-reconciled-claim").await;
        let bead_id = "hsm-reconciled-claim";
        link_task(&pool, company_id, task_id, bead_id).await;
        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            bead_id,
            "applied",
            Some("lost_success"),
            Some("in_progress"),
            Some("reconciled_applied"),
        )
        .await;

        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn every_linked_bead_must_have_a_settled_claim(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-every-linked-bead").await;
        link_task(&pool, company_id, task_id, "hsm-linked-a").await;
        link_task(&pool, company_id, task_id, "hsm-linked-b").await;
        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            "hsm-linked-a",
            "applied",
            Some("applied"),
            Some("in_progress"),
            Some("applied"),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::ExternalClaimUnsettled)
        );

        insert_claim_operation(
            &pool,
            company_id,
            task_id,
            "hsm-linked-b",
            "applied",
            Some("lost_success"),
            Some("in_progress"),
            Some("reconciled_applied"),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn unlinked_task_execution_admission_is_unchanged(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-unlinked-unchanged").await;
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Ok(TaskAdmissionKind::Fresh)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn effective_operator_hold_refuses_readiness_and_execution(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "admission-operator-hold").await;
        record_operator_override(&pool, company_id, task_id, "hold", None).await;

        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::OperatorHeld)
        );
        assert_eq!(
            execution_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::OperatorHeld)
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn release_clears_only_the_hold_and_ordinary_readiness_still_applies(pool: sqlx::PgPool) {
        let (company_id, predecessor, task_id) =
            seed_company_and_tasks(&pool, "admission-operator-release").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        record_operator_override(&pool, company_id, task_id, "hold", None).await;
        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::OperatorHeld)
        );

        record_operator_override(&pool, company_id, task_id, "release", None).await;
        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::DependencyBlocked),
            "release clears the operator hold but never grants readiness"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn rollback_recomputes_the_hold_without_granting_admission(pool: sqlx::PgPool) {
        let (company_id, predecessor, task_id) =
            seed_company_and_tasks(&pool, "admission-operator-rollback").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        let hold_id = record_operator_override(&pool, company_id, task_id, "hold", None).await;
        record_operator_override(&pool, company_id, task_id, "rollback", Some(hold_id)).await;
        assert_eq!(
            readiness_admission(&pool, company_id, task_id).await,
            Err(TaskAdmissionRefusal::DependencyBlocked),
            "rolling back a hold only removes that hold"
        );

        let restored_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'restored hold','open',3) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        record_operator_override(&pool, company_id, restored_task, "hold", None).await;
        let release_id =
            record_operator_override(&pool, company_id, restored_task, "release", None).await;
        record_operator_override(
            &pool,
            company_id,
            restored_task,
            "rollback",
            Some(release_id),
        )
        .await;
        assert_eq!(
            execution_admission(&pool, company_id, restored_task).await,
            Err(TaskAdmissionRefusal::OperatorHeld),
            "rolling back a release restores the preceding hold"
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn dependency_must_finish_before_admission(pool: sqlx::PgPool) {
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "flywheel-admission-dependency").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(successor)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();

        let mut blocked_tx = pool.begin().await.unwrap();
        let blocked =
            check_checkout_admission_tx(&mut blocked_tx, company_id, successor, "worker-a")
                .await
                .unwrap();
        assert_eq!(blocked, Err(TaskAdmissionRefusal::DependencyBlocked));
        blocked_tx.rollback().await.unwrap();

        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(predecessor)
            .execute(&pool)
            .await
            .unwrap();
        let mut ready_tx = pool.begin().await.unwrap();
        let ready = check_checkout_admission_tx(&mut ready_tx, company_id, successor, "worker-a")
            .await
            .unwrap();
        assert_eq!(ready, Ok(TaskAdmissionKind::Fresh));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn observed_checkout_reports_the_actual_task_lock_wait(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "checkout-lock-wait-observation").await;
        let mut blocker = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 FOR UPDATE")
            .bind(task_id)
            .execute(&mut *blocker)
            .await
            .unwrap();

        let competing_pool = pool.clone();
        let competing = tokio::spawn(async move {
            let mut tx = competing_pool.begin().await.unwrap();
            let observed =
                check_checkout_admission_observed_tx(&mut tx, company_id, task_id, "worker-a")
                    .await
                    .unwrap();
            tx.rollback().await.unwrap();
            observed
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(
            !competing.is_finished(),
            "the observed checkout must really be blocked on the task lock"
        );
        blocker.rollback().await.unwrap();

        let observed = competing.await.unwrap();
        assert_eq!(observed.admission, Ok(TaskAdmissionKind::Fresh));
        assert!(
            observed.lock_wait >= std::time::Duration::from_millis(75),
            "reported lock wait {:?} excluded time demonstrably spent on FOR UPDATE",
            observed.lock_wait
        );
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn human_gate_and_running_execution_refuse_admission(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-human").await;
        sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let mut human_tx = pool.begin().await.unwrap();
        let human = check_checkout_admission_tx(&mut human_tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        assert_eq!(human, Err(TaskAdmissionRefusal::RequiresHuman));
        human_tx.rollback().await.unwrap();

        sqlx::query("UPDATE tasks SET requires_human=false WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm')",
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut running_tx = pool.begin().await.unwrap();
        let running = check_checkout_admission_tx(&mut running_tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        assert_eq!(running, Err(TaskAdmissionRefusal::RunningExecution));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn only_the_active_owner_can_renew(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-renewal").await;
        sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='worker-a',checked_out_until=now()+interval '10 minutes' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut owner_tx = pool.begin().await.unwrap();
        let owner = check_checkout_admission_tx(&mut owner_tx, company_id, task_id, "WORKER-A")
            .await
            .unwrap();
        assert_eq!(owner, Ok(TaskAdmissionKind::Renewal));
        owner_tx.rollback().await.unwrap();

        let mut other_tx = pool.begin().await.unwrap();
        let other = check_checkout_admission_tx(&mut other_tx, company_id, task_id, "worker-b")
            .await
            .unwrap();
        assert_eq!(other, Err(TaskAdmissionRefusal::StateNotOpen));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn tenant_mismatch_is_indistinguishable_from_missing_task(pool: sqlx::PgPool) {
        let (company_a, _, task_a) =
            seed_company_and_tasks(&pool, "flywheel-admission-tenant-a").await;
        let (company_b, _, _) = seed_company_and_tasks(&pool, "flywheel-admission-tenant-b").await;
        assert_ne!(company_a, company_b);
        let mut tx = pool.begin().await.unwrap();
        let result = check_checkout_admission_tx(&mut tx, company_b, task_a, "worker-a")
            .await
            .unwrap();
        assert_eq!(result, Err(TaskAdmissionRefusal::NotFound));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn predecessor_completion_serializes_with_admission(pool: sqlx::PgPool) {
        let (company_id, predecessor, successor) =
            seed_company_and_tasks(&pool, "flywheel-admission-serialization").await;
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(successor)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();

        let mut admission_tx = pool.begin().await.unwrap();
        let blocked =
            check_checkout_admission_tx(&mut admission_tx, company_id, successor, "worker-a")
                .await
                .unwrap();
        assert_eq!(blocked, Err(TaskAdmissionRefusal::DependencyBlocked));

        let update_pool = pool.clone();
        let completion = tokio::spawn(async move {
            sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
                .bind(predecessor)
                .execute(&update_pool)
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        assert!(
            !completion.is_finished(),
            "predecessor completion must wait for the admission observation lock"
        );
        admission_tx.rollback().await.unwrap();
        completion.await.unwrap().unwrap();

        let mut retry_tx = pool.begin().await.unwrap();
        let ready = check_checkout_admission_tx(&mut retry_tx, company_id, successor, "worker-a")
            .await
            .unwrap();
        assert_eq!(ready, Ok(TaskAdmissionKind::Fresh));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn expired_checkout_does_not_block_a_fresh_owner(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-expired").await;
        sqlx::query(
            "UPDATE tasks SET checked_out_by='stale-worker',checked_out_until=now()-interval '1 minute' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let result = check_checkout_admission_tx(&mut tx, company_id, task_id, "fresh-worker")
            .await
            .unwrap();
        assert_eq!(result, Ok(TaskAdmissionKind::Fresh));
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn concurrent_claims_serialize_to_one_owner(pool: sqlx::PgPool) {
        let (company_id, _, task_id) =
            seed_company_and_tasks(&pool, "flywheel-admission-claims").await;
        let mut first_tx = pool.begin().await.unwrap();
        let first = check_checkout_admission_tx(&mut first_tx, company_id, task_id, "worker-a")
            .await
            .unwrap();
        assert_eq!(first, Ok(TaskAdmissionKind::Fresh));

        let second_pool = pool.clone();
        let second = tokio::spawn(async move {
            let mut second_tx = second_pool.begin().await.unwrap();
            check_checkout_admission_tx(&mut second_tx, company_id, task_id, "worker-b")
                .await
                .unwrap()
        });
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        assert!(
            !second.is_finished(),
            "second claim must wait on the task lock"
        );
        sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='worker-a',checked_out_until=now()+interval '10 minutes' WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *first_tx)
        .await
        .unwrap();
        first_tx.commit().await.unwrap();
        assert_eq!(
            second.await.unwrap(),
            Err(TaskAdmissionRefusal::StateNotOpen)
        );
        let owner: Option<String> =
            sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(owner.as_deref(), Some("worker-a"));
    }
}
