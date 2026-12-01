//! The three Company OS operating rules, as ledger queries.
//!
//! Doctrine: `docs/company-os/OPERATING_RULES.md`. Each rule names a way a
//! company dies in the YC-Bench simulation (README "What Makes This Hard") and
//! the one mechanical check that prevents it:
//!
//! - **Adversarial-client spiral**: check failure history on every new task.
//!   [`counterparty_failure_history_tx`] finds a failed sibling task for the
//!   same customer; task admission refuses a fresh checkout on it.
//! - **Memory loss**: after any wipe, read the current state before doing
//!   anything. [`record_context_reset_tx`] / [`record_state_readback_tx`]
//!   append to `agent_context_continuity`; [`state_readback_pending_tx`] is the
//!   gate governed tool admission checks.
//! - **Split staffing**: everyone on one task at a time.
//!   [`agent_live_lease_count_tx`] counts the other live leases an agent holds;
//!   task admission refuses a fresh execution checkout at the policy limit.
//!
//! These functions only read or append; the callers decide what to refuse.

use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

use crate::step_policy::{derive_outcome, PredecessorOutcome};

/// Per-agent live-lease limit when a company has no policy row. Admission
/// paths that need a policy row refuse its absence on their own
/// (`capacity_policy_missing`); this default only keeps the rule strict.
pub const DEFAULT_MAX_ACTIVE_TASKS_PER_AGENT: i32 = 1;

/// Sibling tasks of the same customer, with how each one settled. A sibling is
/// any other task linked to a customer this task is linked to, through
/// `customer_requests`. The terminal-run lookup matches the trigger-rule
/// predecessor query so "failed" has one definition: [`derive_outcome`].
const CUSTOMER_SIBLING_OUTCOME_SQL: &str = r#"
    SELECT DISTINCT ON (sibling.id)
           sibling.id AS task_id,
           sibling.state,
           (SELECT r.status
              FROM agent_runs r
             WHERE r.company_id = $2
               AND r.task_id = sibling.id
               AND r.status IN ('success', 'error', 'cancelled', 'waiting')
             ORDER BY r.finished_at DESC NULLS LAST
             LIMIT 1) AS terminal_run_status
      FROM customer_requests mine
      JOIN customer_requests prior
        ON prior.company_id = mine.company_id
       AND prior.customer_id = mine.customer_id
       AND prior.task_id IS NOT NULL
       AND prior.task_id <> $1
      JOIN tasks sibling
        ON sibling.company_id = prior.company_id
       AND sibling.id = prior.task_id
     WHERE mine.company_id = $2
       AND mine.task_id = $1
       AND mine.customer_id IS NOT NULL
     ORDER BY sibling.id
"#;

#[derive(FromRow)]
struct SiblingOutcomeRow {
    task_id: Uuid,
    state: String,
    terminal_run_status: Option<String>,
}

/// The first failed task (UUID order) among this task's customer siblings, or
/// `None` when the customer has no failure on record or the task is linked to
/// no customer.
pub async fn counterparty_failure_history_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    let siblings = sqlx::query_as::<_, SiblingOutcomeRow>(CUSTOMER_SIBLING_OUTCOME_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_all(&mut **tx)
        .await?;
    Ok(siblings
        .into_iter()
        .find(|row| {
            derive_outcome(&row.state, row.terminal_run_status.as_deref())
                == PredecessorOutcome::Failed
        })
        .map(|row| row.task_id))
}

/// The company's per-agent live-lease limit, read under the policy row lock.
///
/// The lock serializes concurrent fresh checkouts by one agent on different
/// tasks: each locks only its own task, so without it both would count zero
/// leases and both be admitted. Callers lock their task first, then this row,
/// the same order as `company_capacity::lock_company_capacity_tx`.
pub async fn lock_max_active_tasks_per_agent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<i32, sqlx::Error> {
    let limit: Option<i32> = sqlx::query_scalar(
        "SELECT max_active_tasks_per_agent FROM company_autonomy_policies WHERE company_id=$1 FOR UPDATE",
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(limit.unwrap_or(DEFAULT_MAX_ACTIVE_TASKS_PER_AGENT))
}

/// Live leases `agent` holds on tasks other than `task_id`. A lease is live
/// while its task is `in_progress` and `checked_out_until` is in the future;
/// an expired lease is abandoned work, not staffing.
pub async fn agent_live_lease_count_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    agent: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT count(*)::bigint FROM tasks
            WHERE company_id=$1 AND id<>$2
              AND state='in_progress'
              AND checked_out_by IS NOT NULL
              AND lower(btrim(checked_out_by))=lower(btrim($3))
              AND checked_out_until > now()"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(agent)
    .fetch_one(&mut **tx)
    .await
}

/// Record that `actor`'s context was wiped while it held `task_id`.
/// `source` names the wipe (`compact`, `resume`, `clear`).
pub async fn record_context_reset_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    source: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO agent_context_continuity(company_id,task_id,actor,kind,source)
           VALUES($1,$2,btrim($3),'context_reset',$4) RETURNING seq"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(actor)
    .bind(source)
    .fetch_one(&mut **tx)
    .await
}

/// Record that the state identified by `state_digest` (SHA-256 hex) was handed
/// to `actor` for `task_id`. Call only from the code path that delivered it.
pub async fn record_state_readback_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
    state_digest: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO agent_context_continuity(company_id,task_id,actor,kind,source,state_digest)
           VALUES($1,$2,btrim($3),'readback','state_readback',$4) RETURNING seq"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(actor)
    .bind(state_digest)
    .fetch_one(&mut **tx)
    .await
}

/// Whether `actor` has had a context wipe on `task_id` that no state readback
/// has followed yet.
pub async fn state_readback_pending_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    actor: &str,
) -> Result<bool, sqlx::Error> {
    let latest: Option<String> = sqlx::query_scalar(
        r#"SELECT kind FROM agent_context_continuity
            WHERE company_id=$1 AND task_id=$2
              AND lower(btrim(actor))=lower(btrim($3))
            ORDER BY seq DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(actor)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(latest.as_deref() == Some("context_reset"))
}

#[cfg(test)]
mod tests;
