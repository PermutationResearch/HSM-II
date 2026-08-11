//! Contract tests for the task-metadata event-sourcing boundary.
//!
//! The metadata projection remains convenient for operational reads, but the
//! immutable ledger must carry enough information to reconstruct title,
//! specification, ownership, checkout, dependency edges, attachments, and
//! capability references without consulting the projection.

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

async fn seed_task(pool: &PgPool, company_id: Uuid, title: &str, display_number: i32) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,specification,display_number) \
         VALUES($1,$2,'initial specification',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(title)
    .bind(display_number)
    .fetch_one(pool)
    .await
    .expect("seed task")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn metadata_snapshot(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Value {
    let snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT metadata - ARRAY['company_id','task_id']::text[] \
         FROM company_task_metadata_events \
         WHERE company_id=$1 AND task_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .expect("load task metadata snapshot");
    snapshot.0
}

#[sqlx::test(migrations = "./migrations")]
async fn task_creation_appends_complete_metadata_baseline(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-baseline").await;
    let blocker_id = seed_task(&pool, company_id, "blocker", 1).await;
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,specification,owner_persona,assignee_agent_id,
               checked_out_by,checked_out_until,blocked_by_task_id,
               workspace_attachment_paths,capability_refs,display_number
           ) VALUES(
               $1,'metadata task','ship the metadata ledger','owner-agent','agent-id',
               'worker-agent',now()+interval '10 minutes',$2,
               '["workspace/README.md"]'::jsonb,
               '[{"kind":"skill","ref":"rust"}]'::jsonb,2
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(blocker_id)
    .fetch_one(&pool)
    .await
    .expect("create metadata task projection");

    let event: (i64, String, Option<SqlxJson<Value>>, SqlxJson<Value>) = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,from_metadata,metadata
           FROM company_task_metadata_events
           WHERE company_id=$1 AND task_id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load canonical metadata baseline");

    assert_eq!(event.0, 1);
    assert_eq!(event.1, "task_metadata_baseline.v2");
    assert!(event.2.is_none());
    assert_eq!(event.3 .0["title"], "metadata task");
    assert_eq!(event.3 .0["specification"], "ship the metadata ledger");
    assert_eq!(event.3 .0["owner_persona"], "owner-agent");
    assert_eq!(event.3 .0["assignee_agent_id"], "agent-id");
    assert_eq!(event.3 .0["checked_out_by"], "worker-agent");
    assert_eq!(event.3 .0["blocked_by_task_id"], blocker_id.to_string());
    assert_eq!(
        event.3 .0["workspace_attachment_paths"],
        json!(["workspace/README.md"])
    );
    assert_eq!(
        event.3 .0["capability_refs"],
        json!([{ "kind": "skill", "ref": "rust" }])
    );
    assert_eq!(event.3 .0["dependencies"], json!([]));
}

#[sqlx::test(migrations = "./migrations")]
async fn metadata_updates_and_dependency_edges_append_replayable_snapshots(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-transition").await;
    let blocker_id = seed_task(&pool, company_id, "blocker", 1).await;
    let task_id = seed_task(&pool, company_id, "before title", 2).await;

    sqlx::query(
        "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) \
         VALUES($1,$2,$3,'operator')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(blocker_id)
    .execute(&pool)
    .await
    .expect("append dependency projection");

    sqlx::query(
        r#"UPDATE tasks SET
               title='after title',
               specification='after specification',
               owner_persona='new-owner',
               checked_out_by='new-worker',
               checked_out_until=now()+interval '20 minutes',
               workspace_attachment_paths='["workspace/PLAN.md"]'::jsonb,
               capability_refs='[{"kind":"sop","ref":"release"}]'::jsonb
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("append metadata transition");

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count metadata history");
    assert_eq!(event_count, 3, "baseline, dependency, and field transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT metadata,aggregate_version,deleted \
         FROM company_replay_task_metadata($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay task metadata");
    assert_eq!(replay.1, 3);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["title"], "after title");
    assert_eq!(replay.0 .0["owner_persona"], "new-owner");
    assert_eq!(replay.0 .0["dependencies"], json!([blocker_id.to_string()]));
    assert_eq!(
        replay.0 .0,
        metadata_snapshot(&pool, company_id, task_id).await
    );

    sqlx::query("DELETE FROM task_dependencies WHERE company_id=$1 AND task_id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("remove dependency projection");
    let replay_after_edge_removal: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT metadata,aggregate_version,deleted \
         FROM company_replay_task_metadata($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay after dependency removal");
    assert_eq!(replay_after_edge_removal.1, 4);
    assert_eq!(replay_after_edge_removal.0 .0["dependencies"], json!([]));
}

#[sqlx::test(migrations = "./migrations")]
async fn metadata_append_failure_rolls_back_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-rollback").await;
    let task_id = seed_task(&pool, company_id, "before rollback", 1).await;

    sqlx::raw_sql(
        r#"CREATE FUNCTION fail_task_metadata_event() RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN
               RAISE EXCEPTION 'forced task metadata event failure';
           END
           $$;
           CREATE TRIGGER fail_task_metadata_event
               BEFORE INSERT ON company_task_metadata_events
               FOR EACH ROW EXECUTE FUNCTION fail_task_metadata_event();"#,
    )
    .execute(&pool)
    .await
    .expect("install failing metadata-event trigger");

    let update = sqlx::query("UPDATE tasks SET title='must roll back' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect_err("metadata append failure must abort projection");
    assert_eq!(database_code(&update).as_deref(), Some("P0001"));

    let title: String = sqlx::query_scalar("SELECT title FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task after metadata rollback");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count metadata history after rollback");
    assert_eq!(title, "before rollback");
    assert_eq!(event_count, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn metadata_predecessor_drift_refuses_the_next_projection_write(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-predecessor").await;
    let task_id = seed_task(&pool, company_id, "projection", 1).await;
    let baseline = metadata_snapshot(&pool, company_id, task_id).await;
    let forged = json!({
        "title": "forged history",
        "specification": "initial specification",
        "owner_persona": null,
        "assignee_agent_id": null,
        "checked_out_by": null,
        "checked_out_until": null,
        "blocked_by_task_id": null,
        "workspace_attachment_paths": [],
        "capability_refs": [],
        "dependencies": []
    });
    sqlx::query(
        r#"INSERT INTO company_task_metadata_events(
               company_id,task_id,aggregate_version,event_type,from_metadata,metadata,actor
           ) VALUES($1,$2,2,'task_metadata_changed.v1',$3,$4,'forged-test')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(SqlxJson(baseline))
    .bind(SqlxJson(forged))
    .execute(&pool)
    .await
    .expect("forge an owner-level metadata event for the drift test");

    let update = sqlx::query("UPDATE tasks SET title='must refuse' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect_err("metadata projection drift must fence the next write");
    assert_eq!(database_code(&update).as_deref(), Some("23514"));
    let title: String = sqlx::query_scalar("SELECT title FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task after predecessor refusal");
    assert_eq!(title, "projection");
}

#[sqlx::test(migrations = "./migrations")]
async fn metadata_replay_reports_projection_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-drift-report").await;
    let task_id = seed_task(&pool, company_id, "projection", 1).await;
    let baseline = metadata_snapshot(&pool, company_id, task_id).await;
    let mut forged = baseline.clone();
    forged["title"] = json!("forged replay");
    sqlx::query(
        r#"INSERT INTO company_task_metadata_events(
               company_id,task_id,aggregate_version,event_type,from_metadata,metadata,actor
           ) VALUES($1,$2,2,'task_metadata_changed.v1',$3,$4,'forged-test')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(SqlxJson(baseline))
    .bind(SqlxJson(forged))
    .execute(&pool)
    .await
    .expect("append forged history for drift report");

    let drift: (SqlxJson<Value>, SqlxJson<Value>, i64, bool, String) = sqlx::query_as(
        r#"SELECT projected_metadata,replayed_metadata,aggregate_version,has_drift,drift_kind
           FROM company_task_metadata_projection_drift($1)
           WHERE task_id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("metadata drift report");
    assert_eq!(drift.0 .0["title"], "projection");
    assert_eq!(drift.1 .0["title"], "forged replay");
    assert_eq!(drift.2, 2);
    assert!(drift.3);
    assert_eq!(drift.4, "metadata_mismatch");
}

#[sqlx::test(migrations = "./migrations")]
async fn metadata_tombstone_is_replayable_and_history_is_immutable(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-tombstone").await;
    let task_id = seed_task(&pool, company_id, "deleted metadata", 1).await;

    sqlx::query("DELETE FROM tasks WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("delete task projection");

    let tombstone: (
        i64,
        String,
        Option<SqlxJson<Value>>,
        Option<SqlxJson<Value>>,
    ) = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,from_metadata,metadata
               FROM company_task_metadata_events
               WHERE company_id=$1 AND task_id=$2
               ORDER BY aggregate_version DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load metadata tombstone");
    assert_eq!(tombstone.0, 2);
    assert_eq!(tombstone.1, "task_deleted.v2");
    assert!(tombstone.2.is_some());
    assert!(tombstone.3.is_none());

    let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT metadata,aggregate_version,deleted \
         FROM company_replay_task_metadata($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted metadata aggregate");
    assert!(replay.0.is_none());
    assert_eq!(replay.1, 2);
    assert!(replay.2);

    let update = sqlx::query(
        "UPDATE company_task_metadata_events SET actor='forged' WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("metadata history must refuse UPDATE");
    assert_eq!(database_code(&update).as_deref(), Some("23514"));

    let delete =
        sqlx::query("DELETE FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .expect_err("metadata history must refuse direct DELETE");
    assert_eq!(database_code(&delete).as_deref(), Some("23514"));

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company erasure must cascade metadata history");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count metadata history after erasure");
    assert_eq!(remaining, 0);
}
