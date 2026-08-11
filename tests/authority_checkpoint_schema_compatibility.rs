//! Authority checkpoints must validate against normalized replay, not the raw
//! event envelope.  Authority v2 stores safe snapshots in event_payload.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name)
         VALUES($1,'authority checkpoint schema') RETURNING id",
    )
    .bind(format!("authority-checkpoint-schema-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn authority_v2_checkpoint_reads_from_normalized_replay(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'schema-owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("owner agent");
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'schema-owner',$2,'active','schema-owner','company_agent',$3)
         RETURNING id",
    )
    .bind(company_id)
    .bind("authority-checkpoint-token")
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("principal token");

    let baseline: SqlxJson<Value> =
        sqlx::query_scalar("SELECT snapshot FROM company_replay_principal_token($1,$2)")
            .bind(company_id)
            .bind(token_id)
            .fetch_one(&pool)
            .await
            .expect("baseline replay");
    let mut current = baseline.0.clone();
    current["status"] = json!("revoked");
    sqlx::query(
        "INSERT INTO company_authority_events(
             company_id,aggregate_kind,aggregate_id,aggregate_version,event_type,
             schema_version,from_snapshot,snapshot,event_payload,actor
         ) VALUES($1,'principal_token',$2,2,'principal_token_changed.v2',2,NULL,NULL,$3,'schema-v2')",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(SqlxJson(json!({
        "previous": baseline.0,
        "current": current,
    })))
    .execute(&pool)
    .await
    .expect("append v2 authority event");

    let mut admin_tx = pool.begin().await.expect("admin transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_admin'")
        .execute(&mut *admin_tx)
        .await
        .expect("admin role");
    let recorded: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_authority_replay_checkpoint($1,'principal_token',$2,$3)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(Uuid::new_v4())
    .fetch_one(&mut *admin_tx)
    .await
    .expect("record v2 authority checkpoint");
    assert_eq!(recorded.0["aggregate_version"], 2);
    admin_tx
        .commit()
        .await
        .expect("commit authority checkpoint");

    let current_checkpoint: Option<(Uuid, SqlxJson<Value>, i64, bool, Uuid)> = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id
               FROM company_current_authority_replay_checkpoint($1,'principal_token',$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_optional(&pool)
    .await
    .expect("read current v2 authority checkpoint");
    let (_, snapshot, version, deleted, _) =
        current_checkpoint.expect("v2 checkpoint must remain current after normalized replay");
    assert_eq!(version, 2);
    assert!(!deleted);
    assert_eq!(snapshot.0["status"], "revoked");
}
