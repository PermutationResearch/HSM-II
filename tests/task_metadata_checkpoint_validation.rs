//! A checkpoint at the current event head is still untrusted until its
//! snapshot agrees with normalized canonical replay.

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

#[sqlx::test(migrations = "./migrations")]
async fn task_metadata_checkpoint_rejects_forged_current_head_snapshot(pool: PgPool) {
    let company_id = seed_company(&pool, "task-metadata-checkpoint-validation").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,specification,display_number) \
         VALUES($1,'canonical title','canonical specification',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed task");

    let (source_event_id, aggregate_version, canonical): (Uuid, i64, SqlxJson<Value>) =
        sqlx::query_as(
            "SELECT id,aggregate_version,metadata \
             FROM company_task_metadata_events \
             WHERE company_id=$1 AND task_id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load canonical task metadata head");
    let mut forged = canonical.0;
    forged["title"] = json!("forged checkpoint title");

    sqlx::query(
        "INSERT INTO company_aggregate_replay_checkpoints(\
             company_id,aggregate_kind,aggregate_id,aggregate_version,\
             source_event_id,snapshot,deleted,request_id,created_by\
         ) VALUES($1,'task_metadata',$2,$3,$4,$5,false,$6,'checkpoint-test')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(aggregate_version)
    .bind(source_event_id)
    .bind(SqlxJson(forged))
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect("insert forged current-head checkpoint");

    let current = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id \
         FROM company_current_replay_checkpoint($1,'task_metadata',$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&pool)
    .await
    .expect("read task metadata checkpoint");
    assert!(
        current.is_none(),
        "a current-head checkpoint with a forged snapshot must be rejected"
    );
}
