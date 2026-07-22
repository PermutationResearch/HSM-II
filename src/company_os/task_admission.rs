//! Canonical task-admission policy for every execution entry point.
//!
//! Coordination, presence, assignment, or a high scheduler score never grant
//! execution authority. Admission is a transaction over the Company OS task
//! row and its dependency rows.

use chrono::{DateTime, Utc};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

/// SQL predicate for a task alias `t`. Keep every frontier/dispatcher query on
/// this exact gate; transactional mutation paths additionally lock the rows.
pub(crate) const FRONTIER_DEPENDENCY_GATE_SQL: &str = r#"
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskAdmissionKind {
    Fresh,
    Renewal,
}

impl TaskAdmissionKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Renewal => "renewal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskAdmissionRefusal {
    NotFound,
    StateNotOpen,
    RequiresHuman,
    DependencyBlocked,
    CheckedOut,
    RunningExecution,
}

impl TaskAdmissionRefusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::NotFound => "task_not_found",
            Self::StateNotOpen => "task_state_not_open",
            Self::RequiresHuman => "requires_human",
            Self::DependencyBlocked => "dependency_blocked",
            Self::CheckedOut => "active_checkout",
            Self::RunningExecution => "running_execution",
        }
    }
}

#[derive(FromRow)]
struct AdmissionTaskRow {
    state: String,
    requires_human: bool,
    checked_out_by: Option<String>,
    checked_out_until: Option<DateTime<Utc>>,
}

/// Lock and evaluate a checkout admission. Dependency rows are SHARE-locked so
/// predecessor completion and successor admission have a deterministic order.
pub(crate) async fn check_checkout_admission_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    requested_agent: &str,
) -> Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error> {
    let Some(task) = sqlx::query_as::<_, AdmissionTaskRow>(
        r#"SELECT state, requires_human, checked_out_by, checked_out_until
           FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(Err(TaskAdmissionRefusal::NotFound));
    };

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

    // Lock every predecessor row in a stable order before evaluating the gate.
    // FOR SHARE conflicts with a concurrent predecessor UPDATE, so either its
    // completion commits first and admission observes it, or admission refuses
    // against the prior state before completion proceeds.
    sqlx::query(
        r#"SELECT predecessor.id
           FROM tasks current_task
           JOIN tasks predecessor
             ON predecessor.id = current_task.blocked_by_task_id
            AND predecessor.company_id = current_task.company_id
           WHERE current_task.id=$1 AND current_task.company_id=$2
           ORDER BY predecessor.id
           FOR SHARE OF predecessor"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query(
        r#"SELECT predecessor.id
           FROM task_dependencies dependency
           JOIN tasks predecessor
             ON predecessor.id = dependency.depends_on_task_id
            AND predecessor.company_id = dependency.company_id
           WHERE dependency.task_id=$1 AND dependency.company_id=$2
           ORDER BY predecessor.id
           FOR SHARE OF predecessor"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&mut **tx)
    .await?;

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

    if kind == TaskAdmissionKind::Fresh {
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

    Ok(Ok(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','test')",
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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
