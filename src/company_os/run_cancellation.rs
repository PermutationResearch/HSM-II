//! One cancellation primitive for live runs.
//!
//! Every stop an operator can reach (per-run interrupt, agent pause, company
//! kill switch) records the same durable intent the runtime-control route has
//! always written: `agent_runs.cancel_requested_at` / `cancel_requested_by`.
//! The executing host observes it through its lease heartbeat and still owns
//! the terminal transition; this module never marks a run finished.
//!
//! Stamping is idempotent (an existing request is never overwritten) and only
//! touches live runs: `running`, plus `deferred`, which is parked but intends
//! to continue, so the intent is already on the row when it resumes.
//! `settlement_pending` is excluded: its work is done and only an external
//! close is owed.
//!
//! Run trees are walked downward through the two ledgers that own parent ->
//! child run lineage: `company_os_subagent_spawns` (parent_run_id ->
//! child_run_id) and `company_os_run_fork_branch_execution_intents`
//! (parent_run_id -> branch_run_id). A child that is bound after its parent
//! was cancelled inherits the request at bind time
//! ([`inherit_parent_cancel_tx`]).

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::run_status::RunStatus;

/// Statuses whose runs a cancel request can still reach.
const LIVE_STATUSES: &[&str] = &[RunStatus::Running.as_str(), RunStatus::Deferred.as_str()];

/// Which live runs to cancel.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LiveRunSelector {
    /// The run and every descendant in its subagent/run-fork tree.
    RunTree(Uuid),
    /// Every live run attributed to one company agent, plus their descendants.
    Agent(Uuid),
    /// Every live run of the company, on every lane.
    Company,
}

const CANCEL_RUN_TREES_SQL: &str = r#"
WITH RECURSIVE edges AS (
    SELECT spawn.parent_run_id, spawn.child_run_id AS run_id
      FROM company_os_subagent_spawns spawn
     WHERE spawn.company_id=$1 AND spawn.child_run_id IS NOT NULL
    UNION ALL
    SELECT branch.parent_run_id, branch.branch_run_id AS run_id
      FROM company_os_run_fork_branch_execution_intents branch
     WHERE branch.company_id=$1 AND branch.branch_run_id IS NOT NULL
), tree(run_id) AS (
    SELECT seed.run_id FROM unnest($2::uuid[]) AS seed(run_id)
    UNION
    SELECT edges.run_id FROM edges JOIN tree ON edges.parent_run_id=tree.run_id
)
UPDATE agent_runs
   SET cancel_requested_at=clock_timestamp(), cancel_requested_by=$3
 WHERE company_id=$1
   AND id IN (SELECT tree.run_id FROM tree)
   AND status = ANY($4)
   AND cancel_requested_at IS NULL
RETURNING id"#;

/// Record cancel intent on every live run the selector names, inside the
/// caller's transaction, and settle those runs' durable background jobs in the
/// same transaction. Returns the runs this call stamped (sorted); runs that
/// already carried a request are not repeated.
///
/// Live delivery belongs after commit: call [`deliver_live_cancel`] with the
/// returned ids.
pub(crate) async fn request_cancel_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    selector: LiveRunSelector,
    actor: &str,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let statuses = LIVE_STATUSES;
    let mut stamped: Vec<Uuid> = match selector {
        LiveRunSelector::Company => {
            sqlx::query_scalar(
                r#"UPDATE agent_runs
                   SET cancel_requested_at=clock_timestamp(), cancel_requested_by=$2
                   WHERE company_id=$1 AND status = ANY($3) AND cancel_requested_at IS NULL
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(actor)
            .bind(statuses)
            .fetch_all(&mut **tx)
            .await?
        }
        LiveRunSelector::RunTree(run_id) => {
            cancel_run_trees_tx(tx, company_id, &[run_id], actor, statuses).await?
        }
        LiveRunSelector::Agent(agent_id) => {
            let seeds: Vec<Uuid> = sqlx::query_scalar(
                r#"SELECT id FROM agent_runs
                   WHERE company_id=$1 AND company_agent_id=$2 AND status = ANY($3)"#,
            )
            .bind(company_id)
            .bind(agent_id)
            .bind(statuses)
            .fetch_all(&mut **tx)
            .await?;
            if seeds.is_empty() {
                Vec::new()
            } else {
                cancel_run_trees_tx(tx, company_id, &seeds, actor, statuses).await?
            }
        }
    };
    stamped.sort_unstable();
    for run_id in &stamped {
        super::background_jobs::cancel_run_jobs_tx(tx, company_id, *run_id, actor).await?;
    }
    Ok(stamped)
}

async fn cancel_run_trees_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    seeds: &[Uuid],
    actor: &str,
    statuses: &[&str],
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(CANCEL_RUN_TREES_SQL)
        .bind(company_id)
        .bind(seeds)
        .bind(actor)
        .bind(statuses)
        .fetch_all(&mut **tx)
        .await
}

/// A child run bound under a parent that already carries a cancel request
/// inherits it, so a cancel cannot be outrun by a spawn that was mid-dispatch
/// when the tree was walked. The parent row is share-locked: a concurrent
/// per-run cancel either committed its stamp first (and is observed here) or
/// waits for this binding to commit (and its tree walk then sees the child).
/// Returns whether the child was stamped.
pub(crate) async fn inherit_parent_cancel_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_run_id: Uuid,
    child_run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let parent_cancel: Option<Option<String>> = sqlx::query_scalar(
        "SELECT cancel_requested_by FROM agent_runs WHERE company_id=$1 AND id=$2 FOR SHARE",
    )
    .bind(company_id)
    .bind(parent_run_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(Some(requested_by)) = parent_cancel else {
        return Ok(false);
    };
    let stamped: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET cancel_requested_at=clock_timestamp(), cancel_requested_by=$3
           WHERE company_id=$1 AND id=$2
             AND status = ANY($4)
             AND cancel_requested_at IS NULL
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(child_run_id)
    .bind(&requested_by)
    .bind(LIVE_STATUSES)
    .fetch_optional(&mut **tx)
    .await?;
    // A run that is only now being bound has not admitted background jobs,
    // so there is no job ledger to settle here.
    Ok(stamped.is_some())
}

/// How often a lane without a lease heartbeat re-reads its durable cancel row.
pub(crate) const DURABLE_CANCEL_POLL: std::time::Duration = std::time::Duration::from_secs(3);

/// Resolve once `run_id` carries a durable cancel request. For lanes that have
/// no lease heartbeat (AgentChat), this is how a per-run interrupt, an agent
/// pause, or the company kill switch reaches the live turn, on any host. A
/// read error is retried on the next poll rather than treated as a cancel.
pub(crate) async fn durable_cancel_requested(pool: sqlx::PgPool, company_id: Uuid, run_id: Uuid) {
    let mut interval = tokio::time::interval(DURABLE_CANCEL_POLL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let requested: Result<Option<bool>, sqlx::Error> = sqlx::query_scalar(
            "SELECT cancel_requested_at IS NOT NULL FROM agent_runs WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_optional(&pool)
        .await;
        match requested {
            Ok(Some(true)) => return,
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%company_id, %run_id, %error, "durable cancel poll failed; retrying");
            }
        }
    }
}

/// Best-effort in-process delivery after the stamping transaction commits.
/// The durable row stays authoritative; a run with no live session on this
/// host is reached by its lease heartbeat instead.
pub(crate) fn deliver_live_cancel(company_id: Uuid, run_ids: &[Uuid]) {
    for run_id in run_ids {
        let _ = super::run_steer::cancel(*run_id);
        let _ = super::detached_work::cancel_run(company_id, *run_id);
    }
}

#[cfg(test)]
mod tests {
    use super::{request_cancel_tx, LiveRunSelector};
    use sqlx::PgPool;
    use uuid::Uuid;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Run cancellation') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
    }

    async fn seed_task(pool: &PgPool, company_id: Uuid, display_number: i32) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Cancellation task','in_progress',$2) RETURNING id",
        )
        .bind(company_id)
        .bind(display_number)
        .fetch_one(pool)
        .await
        .expect("seed task")
    }

    /// Task-bound run on an unregistered lane; `task_lifecycle_authority=none`
    /// satisfies the lane trigger added in 20260727010000.
    async fn seed_run(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        status: &str,
        agent_id: Option<Uuid>,
    ) -> Uuid {
        let finished = super::RunStatus::parse(status).is_some_and(super::RunStatus::is_finished);
        sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta,company_agent_id,finished_at)
               VALUES($1,$2,$3,'claude','{"task_lifecycle_authority":"none"}'::jsonb,$4,
                      CASE WHEN $5::boolean THEN clock_timestamp() ELSE NULL END)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(status)
        .bind(agent_id)
        .bind(finished)
        .fetch_one(pool)
        .await
        .expect("seed run")
    }

    async fn cancel_requested(pool: &PgPool, run_id: Uuid) -> bool {
        sqlx::query_scalar("SELECT cancel_requested_at IS NOT NULL FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(pool)
            .await
            .expect("read cancel flag")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn run_tree_cancel_cascades_to_a_bound_subagent_child(pool: PgPool) {
        let company_id = seed_company(&pool, "run-cancel-tree").await;
        let parent_task = seed_task(&pool, company_id, 1).await;
        let child_task = seed_task(&pool, company_id, 2).await;
        let parent_run = seed_run(&pool, company_id, parent_task, "running", None).await;
        let child_run = seed_run(&pool, company_id, child_task, "running", None).await;
        let unrelated_run = seed_run(&pool, company_id, parent_task, "running", None).await;
        sqlx::query(
            r#"INSERT INTO company_os_subagent_spawns
               (company_id,parent_run_id,parent_task_id,root_run_id,spawn_depth,role,directive,
                spawn_key,actor,child_task_id,child_run_id,dispatch_generation,state,
                dispatch_started_at,bound_at)
               VALUES($1,$2,$3,$2,1,'worker','do the child work',$4,'fixture',$5,$6,
                      gen_random_uuid(),'bound',now(),now())"#,
        )
        .bind(company_id)
        .bind(parent_run)
        .bind(parent_task)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .bind(child_task)
        .bind(child_run)
        .execute(&pool)
        .await
        .expect("seed bound spawn");

        let mut tx = pool.begin().await.expect("tx");
        let stamped = request_cancel_tx(
            &mut tx,
            company_id,
            LiveRunSelector::RunTree(parent_run),
            "operator",
        )
        .await
        .expect("cancel tree");
        tx.commit().await.expect("commit");

        let mut expected = vec![parent_run, child_run];
        expected.sort_unstable();
        assert_eq!(stamped, expected, "parent and its bound child are stamped");
        assert!(
            cancel_requested(&pool, child_run).await,
            "child run carries the parent's cancel"
        );
        assert!(
            !cancel_requested(&pool, unrelated_run).await,
            "a run outside the tree is untouched"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_cancel_stamps_live_runs_and_leaves_terminal_runs(pool: PgPool) {
        let company_id = seed_company(&pool, "run-cancel-company").await;
        let task_id = seed_task(&pool, company_id, 1).await;
        let running = seed_run(&pool, company_id, task_id, "running", None).await;
        let finished = seed_run(&pool, company_id, task_id, "success", None).await;

        let mut tx = pool.begin().await.expect("tx");
        let stamped = request_cancel_tx(&mut tx, company_id, LiveRunSelector::Company, "operator")
            .await
            .expect("cancel company");
        let repeat = request_cancel_tx(&mut tx, company_id, LiveRunSelector::Company, "operator")
            .await
            .expect("repeat cancel company");
        tx.commit().await.expect("commit");

        assert_eq!(stamped, vec![running], "only the live run is stamped");
        assert!(repeat.is_empty(), "a second request does not restamp");
        assert!(
            !cancel_requested(&pool, finished).await,
            "a terminal run is never stamped"
        );
    }
}
