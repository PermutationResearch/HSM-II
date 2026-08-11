//! Contract tests for the immutable goal/project aggregate boundary.
//!
//! The CRUD rows remain projections for existing callers.  These tests exercise
//! the stronger guarantee: every live aggregate starts with a complete baseline,
//! each projection write appends a predecessor-linked snapshot, replay is
//! deterministic, and ordinary deletion leaves a tombstone.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn goal_history_replays_create_update_and_delete(pool: PgPool) {
    let company_id = seed_company(&pool, "goal-event-source").await;
    let goal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO goals(
               company_id,title,description,status,sort_order,paperclip_goal_id,paperclip_snapshot
           ) VALUES($1,'initial','first description','active',3,'paperclip-1','{"priority":"high"}'::jsonb)
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create goal projection");

    let baseline: (i64, String, Option<SqlxJson<Value>>, SqlxJson<Value>) = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,from_snapshot,snapshot
           FROM company_goal_events WHERE company_id=$1 AND goal_id=$2"#,
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("load goal baseline");
    assert_eq!(baseline.0, 1);
    assert_eq!(baseline.1, "goal_baseline.v2");
    assert!(baseline.2.is_none());
    assert_eq!(baseline.3 .0["title"], "initial");
    assert_eq!(baseline.3 .0["paperclip_goal_id"], "paperclip-1");

    sqlx::query(
        "UPDATE goals SET title='revised',status='done',parent_goal_id=$3,sort_order=8 WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .bind(None::<Uuid>)
    .execute(&pool)
    .await
    .expect("append goal transition");

    let replay: (SqlxJson<Value>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_goal($1,$2)")
            .bind(company_id)
            .bind(goal_id)
            .fetch_one(&pool)
            .await
            .expect("replay revised goal");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["title"], "revised");
    assert_eq!(replay.0 .0["status"], "done");
    assert_eq!(replay.0 .0["sort_order"], 8);

    sqlx::query("DELETE FROM goals WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("delete goal projection");

    let deleted: (Option<SqlxJson<Value>>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_goal($1,$2)")
            .bind(company_id)
            .bind(goal_id)
            .fetch_one(&pool)
            .await
            .expect("replay deleted goal");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);

    let update_after_delete =
        sqlx::query("UPDATE goals SET status='active' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(goal_id)
            .execute(&pool)
            .await
            .expect("updating an absent deleted projection is a no-op");
    assert_eq!(update_after_delete.rows_affected(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn project_history_replays_hierarchy_and_kind(pool: PgPool) {
    let company_id = seed_company(&pool, "project-event-source").await;
    let parent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title,description,status,sort_order,kind) VALUES($1,'parent','container','active',1,'research') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create parent project");
    let child_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title,parent_project_id,kind) VALUES($1,'child',$2,'work') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_id)
    .fetch_one(&pool)
    .await
    .expect("create child project");

    sqlx::query(
        "UPDATE projects SET status='paused',kind='personal' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(child_id)
    .execute(&pool)
    .await
    .expect("append project transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_project($1,$2)",
    )
    .bind(company_id)
    .bind(child_id)
    .fetch_one(&pool)
    .await
    .expect("replay child project");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["parent_project_id"], parent_id.to_string());
    assert_eq!(replay.0 .0["status"], "paused");
    assert_eq!(replay.0 .0["kind"], "personal");

    let drift: (Uuid, SqlxJson<Value>, SqlxJson<Value>, i64, bool, String) = sqlx::query_as(
        r#"SELECT project_id,projected_snapshot,replayed_snapshot,aggregate_version,has_drift,drift_kind
           FROM company_project_projection_drift($1) WHERE project_id=$2"#,
    )
    .bind(company_id)
    .bind(child_id)
    .fetch_one(&pool)
    .await
    .expect("read clean project drift report");
    assert_eq!(drift.0, child_id);
    assert_eq!(drift.1 .0, drift.2 .0);
    assert_eq!(drift.3, 2);
    assert!(!drift.4);
    assert_eq!(drift.5, "in_sync");
}

#[sqlx::test(migrations = "./migrations")]
async fn goal_and_project_event_ledgers_reject_mutation_and_report_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "aggregate-drift").await;
    let goal_id: Uuid =
        sqlx::query_scalar("INSERT INTO goals(company_id,title) VALUES($1,'goal') RETURNING id")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("create goal");
    let project_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title) VALUES($1,'project') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create project");

    let goal_update = sqlx::query("UPDATE company_goal_events SET actor='forged' WHERE goal_id=$1")
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect_err("goal history must be append-only");
    assert_eq!(database_code(&goal_update).as_deref(), Some("23514"));

    let project_update =
        sqlx::query("UPDATE company_project_events SET actor='forged' WHERE project_id=$1")
            .bind(project_id)
            .execute(&pool)
            .await
            .expect_err("project history must be append-only");
    assert_eq!(database_code(&project_update).as_deref(), Some("23514"));

    // Owner-level history divergence is visible even before a projection write
    // occurs.  The next report must not call the projection clean.
    let baseline: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("load goal baseline snapshot");
    let mut forged = baseline.0.clone();
    forged["title"] = json!("forged history");
    sqlx::query(
        r#"INSERT INTO company_goal_events(
               company_id,goal_id,aggregate_version,event_type,from_snapshot,snapshot,actor
           ) VALUES($1,$2,2,'goal_changed.v1',$3,$4,'owner-test')"#,
    )
    .bind(company_id)
    .bind(goal_id)
    .bind(SqlxJson(baseline.0))
    .bind(SqlxJson(forged))
    .execute(&pool)
    .await
    .expect("append divergent owner history");
    let report: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_goal_projection_drift($1) WHERE goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("read divergent goal report");
    assert!(report.0);
    assert_eq!(report.1, "snapshot_mismatch");
}

#[sqlx::test(migrations = "./migrations")]
async fn event_envelope_records_provenance_and_fences_retry_keys(pool: PgPool) {
    let company_id = seed_company(&pool, "event-envelope").await;
    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();

    let mut create_tx = pool.begin().await.expect("begin enveloped create");
    sqlx::query("SELECT set_config('hsm.event_causation_id',$1,true)")
        .bind(causation_id.to_string())
        .execute(&mut *create_tx)
        .await
        .expect("set causation setting");
    sqlx::query("SELECT set_config('hsm.event_correlation_id',$1,true)")
        .bind(correlation_id.to_string())
        .execute(&mut *create_tx)
        .await
        .expect("set correlation setting");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','create-goal-1',true)")
        .execute(&mut *create_tx)
        .await
        .expect("set create idempotency setting");
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title) VALUES($1,'enveloped') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&mut *create_tx)
    .await
    .expect("create enveloped goal");
    create_tx.commit().await.expect("commit enveloped create");

    let envelope: (Option<Uuid>, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT causation_id,correlation_id,idempotency_key FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("read event envelope");
    assert_eq!(envelope.0, Some(causation_id));
    assert_eq!(envelope.1, Some(correlation_id));
    assert_eq!(envelope.2.as_deref(), Some("create-goal-1"));

    let mut transition_tx = pool.begin().await.expect("begin enveloped transition");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','transition-goal-1',true)")
        .execute(&mut *transition_tx)
        .await
        .expect("set transition idempotency setting");
    sqlx::query("UPDATE goals SET status='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&mut *transition_tx)
        .await
        .expect("append enveloped transition");
    transition_tx
        .commit()
        .await
        .expect("commit enveloped transition");

    let mut retry_tx = pool.begin().await.expect("begin duplicate retry");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','transition-goal-1',true)")
        .execute(&mut *retry_tx)
        .await
        .expect("set duplicate retry key");
    let retry = sqlx::query("UPDATE goals SET status='active' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&mut *retry_tx)
        .await
        .expect_err("duplicate idempotency key must fail closed");
    assert_eq!(database_code(&retry).as_deref(), Some("23505"));
    retry_tx.rollback().await.expect("rollback duplicate retry");

    let state: String = sqlx::query_scalar("SELECT status FROM goals WHERE id=$1")
        .bind(goal_id)
        .fetch_one(&pool)
        .await
        .expect("read state after rejected retry");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("count events after rejected retry");
    assert_eq!(state, "done");
    assert_eq!(event_count, 2);
}
