use super::*;
use crate::company_os::bead_correlation::CorrelationError;
use chrono::{DateTime, Utc};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_settlement_promotes_exact_run_and_snapshot_atomically(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-pending-promotion").await;
    let run_id = successful_run(&pool, company_id, task_id).await;
    link_and_settle_close(
        &pool,
        company_id,
        task_id,
        "hsm-terminal-pending-promotion",
        run_id,
        "pending-promotion",
        false,
        "system",
    )
    .await;
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_status,finished_at,run_id
           ) VALUES($1,$2,'settlement_pending',NULL,$3)"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .unwrap();
    let trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces(
               company_id,run_id,task_id,actor,prompt_hash,context_snapshot,outcome,trace_complete
           ) VALUES($1,$2,$3,'test','pending-trace','{}','settlement_pending',true)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let mut rollback_tx = pool.begin().await.unwrap();
    settle_task_terminal_tx(
        &mut rollback_tx,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .unwrap()
    .unwrap();
    let promoted: (String, String, String) = sqlx::query_as(
        r#"SELECT task.state,run.status,snapshot.run_status
           FROM tasks task
           JOIN agent_runs run ON run.id=task.terminal_run_id
           JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
           WHERE task.id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&mut *rollback_tx)
    .await
    .unwrap();
    assert_eq!(
        promoted,
        ("done".into(), "success".into(), "success".into())
    );
    let promoted_trace: String =
        sqlx::query_scalar("SELECT outcome FROM agent_run_traces WHERE id=$1")
            .bind(trace_id)
            .fetch_one(&mut *rollback_tx)
            .await
            .unwrap();
    assert_eq!(promoted_trace, "success");
    rollback_tx.rollback().await.unwrap();

    let rolled_back: (
        String,
        String,
        Option<DateTime<Utc>>,
        String,
        Option<DateTime<Utc>>,
    ) = sqlx::query_as(
        r#"SELECT task.state,run.status,run.finished_at,
                      snapshot.run_status,snapshot.finished_at
               FROM tasks task
               JOIN agent_runs run ON run.id=task.terminal_run_id
               JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
               WHERE task.id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rolled_back.0, "close_pending");
    assert_eq!(rolled_back.1, "settlement_pending");
    assert!(rolled_back.2.is_none());
    assert_eq!(rolled_back.3, "settlement_pending");
    assert!(rolled_back.4.is_none());
    let rolled_back_trace: String =
        sqlx::query_scalar("SELECT outcome FROM agent_run_traces WHERE id=$1")
            .bind(trace_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(rolled_back_trace, "settlement_pending");

    let mut commit_tx = pool.begin().await.unwrap();
    settle_task_terminal_tx(
        &mut commit_tx,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .unwrap()
    .unwrap();
    commit_tx.commit().await.unwrap();
    let committed: (String, String, bool, String, bool) = sqlx::query_as(
        r#"SELECT task.state,run.status,run.finished_at IS NOT NULL,
                  snapshot.run_status,snapshot.finished_at IS NOT NULL
           FROM tasks task
           JOIN agent_runs run ON run.id=task.terminal_run_id
           JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
           WHERE task.id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        committed,
        (
            "done".into(),
            "success".into(),
            true,
            "success".into(),
            true
        )
    );
    let committed_trace: String =
        sqlx::query_scalar("SELECT outcome FROM agent_run_traces WHERE id=$1")
            .bind(trace_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(committed_trace, "success");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_settlement_refuses_a_mismatched_snapshot_identity(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-snapshot-identity").await;
    let run_id = successful_run(&pool, company_id, task_id).await;
    link_and_settle_close(
        &pool,
        company_id,
        task_id,
        "hsm-terminal-snapshot-identity",
        run_id,
        "snapshot-identity",
        false,
        "system",
    )
    .await;
    let wrong_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_status,finished_at,run_id
           ) VALUES($1,$2,'running',NULL,$3)"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(wrong_run_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let error = settle_task_terminal_tx(
        &mut tx,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .expect_err("mismatched task snapshot must abort terminal promotion");
    assert!(error
        .to_string()
        .contains("exact settlement-pending snapshot"));
    tx.rollback().await.unwrap();

    let unchanged: (String, String, Option<DateTime<Utc>>, Uuid, String) = sqlx::query_as(
        r#"SELECT task.state,run.status,run.finished_at,
                  snapshot.run_id,snapshot.run_status
           FROM tasks task
           JOIN agent_runs run ON run.id=task.terminal_run_id
           JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
           WHERE task.id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        unchanged,
        (
            "close_pending".into(),
            "settlement_pending".into(),
            None,
            wrong_run_id,
            "running".into(),
        )
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_link_reopen_race_cannot_reuse_stale_generation(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-link-reopen-race").await;
    let existing_bead = "hsm-terminal-link-reopen-existing";
    let racing_bead = "hsm-terminal-link-reopen-racing";
    let run_a = successful_run(&pool, company_id, task_id).await;
    link_and_settle_close(
        &pool,
        company_id,
        task_id,
        existing_bead,
        run_a,
        "link-reopen-a",
        false,
        "system",
    )
    .await;

    let mut terminal_tx = pool.begin().await.expect("terminal transaction");
    sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&mut *terminal_tx)
        .await
        .expect("terminal task lock");
    let terminal_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *terminal_tx)
        .await
        .expect("terminal backend pid");

    let linker_name = format!("hsm-terminal-link-race-{}", Uuid::new_v4());
    let linker_options = pool
        .connect_options()
        .as_ref()
        .clone()
        .application_name(&linker_name);
    let linker_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(linker_options)
        .await
        .expect("linker pool");
    let linker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&linker_pool)
        .await
        .expect("linker backend pid");
    let linker_call_pool = linker_pool.clone();
    let linker = tokio::spawn(async move {
        link_bead_to_task(
            &linker_call_pool,
            company_id,
            racing_bead,
            task_id,
            "test",
            "owner",
        )
        .await
    });

    let waiting_query = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let evidence: Option<String> = sqlx::query_scalar(
                r#"SELECT activity.query
                   FROM pg_stat_activity activity
                   WHERE activity.pid=$1
                     AND activity.wait_event_type='Lock'
                     AND $2=ANY(pg_blocking_pids(activity.pid))"#,
            )
            .bind(linker_pid)
            .bind(terminal_pid)
            .fetch_optional(&pool)
            .await
            .expect("inspect link lock wait");
            if let Some(query) = evidence {
                break query;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("linker must block on the terminal transaction's task-row lock");
    assert!(
        waiting_query.contains("company_runtime_link_bead_to_task"),
        "linker must be waiting in the constrained procedure that owns the canonical task-row lock: {waiting_query}"
    );

    let proof = settle_task_terminal_tx(
        &mut terminal_tx,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_a),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(proof.linked_beads(), 1);
    terminal_tx.commit().await.expect("commit terminal task");

    let link_error = linker
        .await
        .expect("linker task")
        .expect_err("waiting first-time link must observe the terminal state");
    assert!(matches!(
        link_error,
        CorrelationError::Refused(ref code) if code == "bead_link_task_not_open"
    ));
    let raced_links: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM bead_task_correlations WHERE company_id=$1 AND task_id=$2 AND bead_id=$3 AND phase='linked'",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(racing_bead)
    .fetch_one(&pool)
    .await
    .unwrap();
    let raced_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_bead_link' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(racing_bead)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((raced_links, raced_receipts), (0, 0));
    linker_pool.close().await;

    sqlx::query("UPDATE tasks SET state='open' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("reopen task");
    link_bead_to_task(&pool, company_id, racing_bead, task_id, "test", "owner")
        .await
        .expect("reopened task accepts a new link");

    let run_b = successful_run(&pool, company_id, task_id).await;
    for bead_id in [existing_bead, racing_bead] {
        stamp_completion(&pool, company_id, bead_id, run_b, "owner")
            .await
            .unwrap();
    }
    sqlx::query(
        "UPDATE tasks SET state='close_pending',terminal_run_id=$3 WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_b)
    .execute(&pool)
    .await
    .expect("enter successor terminal generation");

    let mut stale_tx = pool.begin().await.unwrap();
    let refusal = settle_task_terminal_tx(
        &mut stale_tx,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_b),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(refusal, TerminalSettlementRefusal::ExternalCloseUnsettled);
    let evidence = terminal_link_evidence_tx(&mut stale_tx, company_id, task_id, Some(run_b))
        .await
        .unwrap();
    assert_eq!(evidence.len(), 2);
    assert_eq!(
        evidence
            .iter()
            .find(|link| link.bead_id == existing_bead)
            .and_then(|link| link.violation.as_deref()),
        Some("external_close_stale_run")
    );
    assert_eq!(
        evidence
            .iter()
            .find(|link| link.bead_id == racing_bead)
            .and_then(|link| link.violation.as_deref()),
        Some("external_close_missing")
    );
    stale_tx.rollback().await.unwrap();

    let trigger_error = sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect_err("database trigger must reject stale and missing close evidence");
    assert!(trigger_error
        .to_string()
        .contains("linked task terminal settlement refused"));
    let terminal_context: (String, Option<Uuid>, i64) =
        sqlx::query_as("SELECT state,terminal_run_id,terminal_generation FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(terminal_context, ("close_pending".into(), Some(run_b), 2));
}
