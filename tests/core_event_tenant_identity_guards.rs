//! Core immutable event rows must not mix a tenant with another tenant's
//! aggregate UUID.  The v1 payloads intentionally omit these identities, so
//! the append boundary is the authoritative check.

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
async fn core_event_appends_cannot_cross_tenant_aggregate_identity(pool: PgPool) {
    let company_a = seed_company(&pool, "core-identity-a").await;
    let company_b = seed_company(&pool, "core-identity-b").await;

    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'tenant-b task','open',1) RETURNING id",
    )
    .bind(company_b)
    .fetch_one(&pool)
    .await
    .expect("seed tenant-b task");
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title,description,status,sort_order,paperclip_snapshot)
         VALUES($1,'tenant-b goal','description','active',1,'{}'::jsonb) RETURNING id",
    )
    .bind(company_b)
    .fetch_one(&pool)
    .await
    .expect("seed tenant-b goal");
    let project_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title,description,status,sort_order,kind)
         VALUES($1,'tenant-b project','description','active',1,'work') RETURNING id",
    )
    .bind(company_b)
    .fetch_one(&pool)
    .await
    .expect("seed tenant-b project");

    let task_state_insert = sqlx::query(
        "INSERT INTO company_task_state_events(
             company_id,task_id,aggregate_version,event_type,
             from_state,to_state,actor
         ) VALUES($1,$2,2,'task_state_changed.v1','open','blocked','cross-tenant-test')",
    )
    .bind(company_a)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("task-state history must reject a cross-tenant aggregate");
    assert_eq!(database_code(&task_state_insert).as_deref(), Some("23514"));

    let metadata: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT metadata FROM company_task_metadata_events
         WHERE company_id=$1 AND task_id=$2 AND aggregate_version=1",
    )
    .bind(company_b)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load task metadata baseline");
    let mut changed_metadata = metadata.0.clone();
    changed_metadata["title"] = json!("forged across tenants");
    let task_metadata_insert = sqlx::query(
        "INSERT INTO company_task_metadata_events(
             company_id,task_id,aggregate_version,event_type,
             from_metadata,metadata,actor
         ) VALUES($1,$2,2,'task_metadata_changed.v1',$3,$4,'cross-tenant-test')",
    )
    .bind(company_a)
    .bind(task_id)
    .bind(metadata)
    .bind(SqlxJson(changed_metadata))
    .execute(&pool)
    .await
    .expect_err("task metadata history must reject a cross-tenant aggregate");
    assert_eq!(
        database_code(&task_metadata_insert).as_deref(),
        Some("23514")
    );

    let goal_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_goal_events
         WHERE company_id=$1 AND goal_id=$2 AND aggregate_version=1",
    )
    .bind(company_b)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("load goal baseline");
    let mut changed_goal = goal_snapshot.0.clone();
    changed_goal["title"] = json!("forged across tenants");
    let goal_insert = sqlx::query(
        "INSERT INTO company_goal_events(
             company_id,goal_id,aggregate_version,event_type,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,2,'goal_changed.v1',$3,$4,'cross-tenant-test')",
    )
    .bind(company_a)
    .bind(goal_id)
    .bind(goal_snapshot)
    .bind(SqlxJson(changed_goal))
    .execute(&pool)
    .await
    .expect_err("goal history must reject a cross-tenant aggregate");
    assert_eq!(database_code(&goal_insert).as_deref(), Some("23514"));

    let project_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_project_events
         WHERE company_id=$1 AND project_id=$2 AND aggregate_version=1",
    )
    .bind(company_b)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("load project baseline");
    let mut changed_project = project_snapshot.0.clone();
    changed_project["title"] = json!("forged across tenants");
    let project_insert = sqlx::query(
        "INSERT INTO company_project_events(
             company_id,project_id,aggregate_version,event_type,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,2,'project_changed.v1',$3,$4,'cross-tenant-test')",
    )
    .bind(company_a)
    .bind(project_id)
    .bind(project_snapshot)
    .bind(SqlxJson(changed_project))
    .execute(&pool)
    .await
    .expect_err("project history must reject a cross-tenant aggregate");
    assert_eq!(database_code(&project_insert).as_deref(), Some("23514"));

    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT count(*) FROM company_task_state_events WHERE company_id=$1 AND task_id=$2),
             (SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2),
             (SELECT count(*) FROM company_goal_events WHERE company_id=$1 AND goal_id=$3),
             (SELECT count(*) FROM company_project_events WHERE company_id=$1 AND project_id=$4)",
    )
    .bind(company_b)
    .bind(task_id)
    .bind(goal_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("count untouched tenant-b histories");
    assert_eq!(counts, (1, 1, 1, 1));
}

#[sqlx::test(migrations = "./migrations")]
async fn core_event_tenant_guard_allows_same_tenant_updates_and_tombstones(pool: PgPool) {
    let company_id = seed_company(&pool, "core-identity-valid").await;
    let goal_id: Uuid =
        sqlx::query_scalar("INSERT INTO goals(company_id,title) VALUES($1,'valid') RETURNING id")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("seed goal");

    sqlx::query("UPDATE goals SET title='changed' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("same-tenant goal update remains appendable");
    sqlx::query("DELETE FROM goals WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("same-tenant tombstone remains appendable");

    let history: (i64, String, Option<SqlxJson<Value>>) = sqlx::query_as(
        "SELECT aggregate_version,event_type,snapshot
         FROM company_goal_events
         WHERE company_id=$1 AND goal_id=$2
         ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("read same-tenant tombstone");
    assert_eq!(history.0, 3);
    assert_eq!(history.1, "goal_deleted.v2");
    assert!(history.2.is_none());
}
