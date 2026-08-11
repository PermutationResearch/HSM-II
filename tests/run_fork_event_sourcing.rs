//! Regression coverage for replayable run-fork and branch projections.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("run-fork-events-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn run_fork_and_branch_history_replays_repairs_and_erases(pool: PgPool) {
    let company_id = company(&pool).await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'parent',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("task");
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status) VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("run");
    let fork_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_run_forks(company_id,parent_run_id,fork_point_sequence,created_by)
         VALUES($1,$2,0,'operator') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_run)
    .fetch_one(&pool)
    .await
    .expect("fork");
    let branch_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_run_fork_branches(company_id,fork_id,label,workspace_slug,budget_scope)
         VALUES($1,$2,'one','workspace-one','budget-one') RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_one(&pool)
    .await
    .expect("branch");
    let _second_branch: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_run_fork_branches(company_id,fork_id,label,workspace_slug,budget_scope)
         VALUES($1,$2,'two','workspace-two','budget-two') RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_one(&pool)
    .await
    .expect("second branch");

    let initial_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM company_run_fork_events WHERE company_id=$1 AND fork_id=$2),
                (SELECT count(*) FROM company_run_fork_branch_events WHERE company_id=$1 AND branch_id=$3)",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(branch_id)
    .fetch_one(&pool)
    .await
    .expect("baseline counts");
    assert_eq!(initial_counts, (1, 1));

    sqlx::query(
        "UPDATE company_os_run_fork_branches SET state='won',settled_at=clock_timestamp()
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(branch_id)
    .execute(&pool)
    .await
    .expect("branch transition");
    sqlx::query(
        "UPDATE company_os_run_forks SET winner_branch_id=$2,selection_rationale='selected',selected_at=clock_timestamp()
         WHERE company_id=$1 AND id=$3",
    )
    .bind(company_id)
    .bind(branch_id)
    .bind(fork_id)
    .execute(&pool)
    .await
    .expect("fork transition");

    let replay_branch: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_run_fork_branch($1,$2)",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_one(&pool)
    .await
    .expect("replay branch");
    assert_eq!(replay_branch.1, 2);
    assert!(!replay_branch.2);
    assert_eq!(replay_branch.0 .0["state"], "won");

    let replay_fork: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_run_fork($1,$2)",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_one(&pool)
    .await
    .expect("replay fork");
    assert_eq!(replay_fork.1, 2);
    assert_eq!(replay_fork.0 .0["winner_branch_id"], branch_id.to_string());

    let mutation = sqlx::query(
        "UPDATE company_run_fork_events SET actor='forged' WHERE company_id=$1 AND fork_id=$2",
    )
    .bind(company_id)
    .bind(fork_id)
    .execute(&pool)
    .await
    .expect_err("fork history must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("ALTER TABLE company_os_run_fork_branches DISABLE TRIGGER company_run_fork_branch_before_update")
        .execute(&pool)
        .await
        .expect("disable branch event trigger");
    sqlx::query(
        "UPDATE company_os_run_fork_branches SET state='archived' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(branch_id)
    .execute(&pool)
    .await
    .expect("forge branch projection");
    sqlx::query("ALTER TABLE company_os_run_fork_branches ENABLE TRIGGER company_run_fork_branch_before_update")
        .execute(&pool)
        .await
        .expect("restore branch event trigger");
    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_run_fork_projection_drift($1)
          WHERE aggregate_kind='run_fork_branch' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_one(&pool)
    .await
    .expect("branch drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_run_fork_branch($1,$2,$3)")
            .bind(company_id)
            .bind(branch_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair branch projection");
    assert_eq!(repaired.0["idempotent"], false);
    let repaired_state: String = sqlx::query_scalar(
        "SELECT state FROM company_os_run_fork_branches WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_one(&pool)
    .await
    .expect("repaired branch");
    assert_eq!(repaired_state, "won");

    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_run_fork_replay_checkpoint($1,'run_fork', $2, $3)",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("fork checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    // The shared checkpoint API must dispatch to the typed run-fork cache;
    // callers should not need to know that this aggregate uses a separate
    // checkpoint table.
    let generic_checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'run_fork',$2,$3)")
            .bind(company_id)
            .bind(fork_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("generic fork checkpoint");
    assert_eq!(generic_checkpoint.0["aggregate_version"], 2);
    let generic_current: (Uuid, SqlxJson<Value>, i64, bool, Uuid) = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id
           FROM company_current_replay_checkpoint($1,'run_fork',$2)",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_one(&pool)
    .await
    .expect("generic current fork checkpoint");
    assert_eq!(generic_current.2, 2);
    assert!(!generic_current.3);
    assert_eq!(
        generic_current.1 .0["winner_branch_id"],
        branch_id.to_string()
    );

    let generic_repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'run_fork_branch',$2,$3)")
            .bind(company_id)
            .bind(branch_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("generic branch projection repair");
    assert_eq!(generic_repaired.0["idempotent"], false);

    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'run_fork',$2)")
            .bind(company_id)
            .bind(fork_id)
            .fetch_one(&pool)
            .await
            .expect("fork stream export");
    assert_eq!(exported.0["aggregate_kind"], "run_fork");
    assert_eq!(exported.0["aggregate_version"], 2);

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("tenant erasure");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_run_fork_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("event erasure");
    assert_eq!(remaining, 0);
}
