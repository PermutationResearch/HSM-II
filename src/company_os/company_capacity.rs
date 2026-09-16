//! One transaction-scoped capacity fence for canonical task slot writers.

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompanyCapacityGuard {
    pub autonomy_enabled: bool,
    pub kill_switch: bool,
    pub max_concurrent_runs: i32,
    pub daily_budget_cents: Option<i64>,
    pub occupied_other_tasks: i64,
}

impl CompanyCapacityGuard {
    pub(crate) fn available(self) -> bool {
        self.autonomy_enabled
            && !self.kill_switch
            && self.occupied_other_tasks < i64::from(self.max_concurrent_runs)
    }
}

/// Why a canonical writer must not proceed, or `None` when it may.
///
/// A missing `company_autonomy_policies` row is `capacity_policy_missing`:
/// the absence of a policy is a refusal, never an absence of limits. Before
/// 2026-09-15 three writers treated `None` as "no fence", which admitted
/// unattended work for every company that had never written a policy row
/// (review finding AG-1). The claim lane always refused; this makes every
/// canonical writer agree.
pub(crate) fn admission_refusal(capacity: Option<CompanyCapacityGuard>) -> Option<&'static str> {
    match capacity {
        None => Some("capacity_policy_missing"),
        Some(guard) if !guard.available() => Some("company_capacity_unavailable"),
        Some(_) => None,
    }
}

/// Lock the company policy row and observe all other running or reserved task
/// slots in one READ COMMITTED snapshot. Callers must lock their target task
/// first so every canonical writer follows task -> policy ordering.
pub(crate) async fn lock_company_capacity_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<CompanyCapacityGuard>, sqlx::Error> {
    let policy: Option<(bool, bool, i32, Option<i64>)> = sqlx::query_as(
        r#"SELECT autonomy_enabled,kill_switch,max_concurrent_runs,
                  CASE WHEN daily_budget_usd > 0 THEN round(daily_budget_usd*100)::bigint END
           FROM company_autonomy_policies WHERE company_id=$1 FOR UPDATE"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((autonomy_enabled, kill_switch, max_concurrent_runs, daily_budget_cents)) = policy
    else {
        return Ok(None);
    };
    let occupied_other_tasks: i64 = sqlx::query_scalar(
        r#"SELECT count(DISTINCT occupied.task_id)::bigint
           FROM (
               SELECT run.task_id
               FROM agent_runs run
               WHERE run.company_id=$1 AND run.status='running'
                 AND run.task_id IS NOT NULL AND run.task_id<>$2
                 AND run.external_system IN ('hsm','hsm_auto','external_adapter')
                 AND COALESCE(run.meta->>'task_lifecycle_authority','canonical') <> 'none'
               UNION
               SELECT operation.task_id
               FROM company_bead_outbox_operations operation
               JOIN tasks task
                 ON task.company_id=operation.company_id AND task.id=operation.task_id
               WHERE operation.company_id=$1 AND operation.operation='claim'
                 AND operation.task_id<>$2 AND task.state='open'
                 AND operation.status IN (
                     'prepared','executing','applied','reconciliation_required'
                 )
           ) occupied"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(Some(CompanyCapacityGuard {
        autonomy_enabled,
        kill_switch,
        max_concurrent_runs,
        daily_budget_cents,
        occupied_other_tasks,
    }))
}

/// Observe whether the target already has a running execution with canonical
/// task-lifecycle authority. Callers hold the target task and company policy
/// locks before this query, so every canonical lane sees the preceding lane's
/// commit before it can insert another running row for the same task.
pub(crate) async fn authoritative_running_task_exists_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM agent_runs run
               WHERE run.company_id=$1 AND run.task_id=$2 AND run.status='running'
                 AND run.external_system IN ('hsm','hsm_auto','external_adapter')
                 AND COALESCE(run.meta->>'task_lifecycle_authority','canonical') <> 'none'
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard(autonomy_enabled: bool, kill_switch: bool, occupied: i64) -> CompanyCapacityGuard {
        CompanyCapacityGuard {
            autonomy_enabled,
            kill_switch,
            max_concurrent_runs: 2,
            daily_budget_cents: None,
            occupied_other_tasks: occupied,
        }
    }

    #[test]
    fn a_missing_policy_row_is_a_refusal_not_an_absence_of_limits() {
        assert_eq!(admission_refusal(None), Some("capacity_policy_missing"));
    }

    #[test]
    fn an_available_policy_admits_and_an_exhausted_one_refuses() {
        assert_eq!(admission_refusal(Some(guard(true, false, 1))), None);
        assert_eq!(
            admission_refusal(Some(guard(true, false, 2))),
            Some("company_capacity_unavailable")
        );
        assert_eq!(
            admission_refusal(Some(guard(true, true, 0))),
            Some("company_capacity_unavailable")
        );
        assert_eq!(
            admission_refusal(Some(guard(false, false, 0))),
            Some("company_capacity_unavailable")
        );
    }
}
