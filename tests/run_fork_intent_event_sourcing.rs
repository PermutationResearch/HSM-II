//! Dispatch-intent rows are projections; their state transitions must be
//! replayable and the transition history must remain immutable.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn execution_intent_history_replays_repairs_and_exports(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("intent-events-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let parent_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'parent',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("parent task");
    let branch_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'branch',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("branch task");
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status) VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .expect("parent run");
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
         VALUES($1,$2,'one','intent-workspace','intent-budget') RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .fetch_one(&pool)
    .await
    .expect("branch");
    let intent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_os_run_fork_branch_execution_intents(
             company_id,fork_id,branch_id,parent_run_id,parent_task_id,branch_task_id,
             fork_point_sequence,parent_event_count,parent_history_digest,actor)
         VALUES($1,$2,$3,$4,$5,$6,0,0,$7,'operator') RETURNING id",
    )
    .bind(company_id)
    .bind(fork_id)
    .bind(branch_id)
    .bind(parent_run)
    .bind(parent_task)
    .bind(branch_task)
    .bind(format!("sha256:{}", "0".repeat(64)))
    .fetch_one(&pool)
    .await
    .expect("intent");
    let baseline_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_run_fork_branch_execution_intent_events
          WHERE company_id=$1 AND intent_id=$2",
    )
    .bind(company_id)
    .bind(intent_id)
    .fetch_one(&pool)
    .await
    .expect("baseline count");
    assert_eq!(baseline_count, 1);

    let generation = Uuid::new_v4();
    sqlx::query(
        "UPDATE company_os_run_fork_branch_execution_intents
            SET state='dispatching',dispatch_generation=$3,dispatch_started_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(intent_id)
    .bind(generation)
    .execute(&pool)
    .await
    .expect("claim intent");
    let child_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
         VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3)) RETURNING id",
    )
    .bind(company_id)
    .bind(branch_task)
    .bind(generation.to_string())
    .fetch_one(&pool)
    .await
    .expect("child run");
    sqlx::query(
        "UPDATE company_os_run_fork_branch_execution_intents
            SET state='bound',branch_run_id=$3,bound_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(intent_id)
    .bind(child_run)
    .execute(&pool)
    .await
    .expect("bind intent");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_run_fork_branch_execution_intent($1,$2)",
    )
    .bind(company_id)
    .bind(intent_id)
    .fetch_one(&pool)
    .await
    .expect("replay intent");
    assert_eq!(replay.1, 3);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["state"], "bound");
    assert_eq!(replay.0 .0["branch_run_id"], child_run.to_string());

    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_run_fork_replay_checkpoint($1,'run_fork_branch_execution_intent',$2,$3)",
    )
    .bind(company_id)
    .bind(intent_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("intent checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 3);

    let generic_checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_replay_checkpoint(
             $1,'run_fork_branch_execution_intent',$2,$3
         )",
    )
    .bind(company_id)
    .bind(intent_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("generic intent checkpoint");
    assert_eq!(generic_checkpoint.0["aggregate_version"], 3);
    let generic_current: (Uuid, SqlxJson<Value>, i64, bool, Uuid) = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id
           FROM company_current_replay_checkpoint(
             $1,'run_fork_branch_execution_intent',$2
           )",
    )
    .bind(company_id)
    .bind(intent_id)
    .fetch_one(&pool)
    .await
    .expect("generic current intent checkpoint");
    assert_eq!(generic_current.2, 3);
    assert!(!generic_current.3);
    assert_eq!(generic_current.1 .0["state"], "bound");
    let generic_repaired: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_rebuild_projection(
             $1,'run_fork_branch_execution_intent',$2,$3
         )",
    )
    .bind(company_id)
    .bind(intent_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("generic intent projection repair");
    assert_eq!(generic_repaired.0["idempotent"], false);

    let exported: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_export_event_stream_head($1,'run_fork_branch_execution_intent',$2)",
    )
    .bind(company_id)
    .bind(intent_id)
    .fetch_one(&pool)
    .await
    .expect("intent export");
    assert_eq!(exported.0["aggregate_version"], 3);

    let mutation = sqlx::query(
        "DELETE FROM company_run_fork_branch_execution_intent_events
          WHERE company_id=$1 AND intent_id=$2",
    )
    .bind(company_id)
    .bind(intent_id)
    .execute(&pool)
    .await
    .expect_err("intent history must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("ALTER TABLE company_os_run_fork_branch_execution_intents DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable intent projection triggers");
    sqlx::query(
        "UPDATE company_os_run_fork_branch_execution_intents SET bound_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(intent_id)
    .execute(&pool)
    .await
    .expect("forge intent projection");
    sqlx::query("ALTER TABLE company_os_run_fork_branch_execution_intents ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("restore intent projection triggers");
    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_run_fork_execution_intent_projection_drift($1)
          WHERE intent_id=$2",
    )
    .bind(company_id)
    .bind(intent_id)
    .fetch_one(&pool)
    .await
    .expect("intent drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_run_fork_branch_execution_intent($1,$2,$3)")
            .bind(company_id)
            .bind(intent_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair intent");
    assert_eq!(repaired.0["idempotent"], false);
    let repaired_state: String = sqlx::query_scalar(
        "SELECT state FROM company_os_run_fork_branch_execution_intents WHERE id=$1",
    )
    .bind(intent_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired intent");
    assert_eq!(repaired_state, "bound");
}
