//! Contract tests for immutable company-agent/org snapshots.

use serde_json::Value;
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
async fn agent_history_replays_full_authority_snapshot_and_stays_in_sync(pool: PgPool) {
    let company_id = seed_company(&pool, "agent-replay").await;
    let manager_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'manager','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create manager");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,title,reports_to,adapter_config) VALUES($1,'builder','worker','Builder',$2,$3) RETURNING id",
    )
    .bind(company_id)
    .bind(manager_id)
    .bind(SqlxJson(serde_json::json!({"lane":"coding"})))
    .fetch_one(&pool)
    .await
    .expect("create report");

    sqlx::query(
        "UPDATE company_agents SET role='reviewer',title='Reviewer',status='inactive',sort_order=4 WHERE id=$1",
    )
    .bind(agent_id)
    .execute(&pool)
    .await
    .expect("append agent transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_agent($1,$2)",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("replay agent history");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["name"], "builder");
    assert_eq!(replay.0 .0["role"], "reviewer");
    assert_eq!(replay.0 .0["reports_to"], manager_id.to_string());
    assert_eq!(replay.0 .0["adapter_config"]["lane"], "coding");
    assert_eq!(replay.0 .0["sort_order"], 4);

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agent_events WHERE company_id=$1 AND agent_id=$2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("count agent history");
    assert_eq!(event_count, 2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_agent_projection_drift($1) WHERE agent_id=$2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("read agent drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");
}

#[sqlx::test(migrations = "./migrations")]
async fn agent_projection_drift_identity_and_tenant_guards_fail_closed(pool: PgPool) {
    let company_id = seed_company(&pool, "agent-drift").await;
    let other_company_id = seed_company(&pool, "agent-other").await;
    let manager_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'manager','worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create manager");
    let other_manager_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'other-manager','worker') RETURNING id",
    )
    .bind(other_company_id)
    .fetch_one(&pool)
    .await
    .expect("create other manager");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,reports_to) VALUES($1,'worker','worker',$2) RETURNING id",
    )
    .bind(company_id)
    .bind(manager_id)
    .fetch_one(&pool)
    .await
    .expect("create worker");

    let tenant_error = sqlx::query("UPDATE company_agents SET reports_to=$1 WHERE id=$2")
        .bind(other_manager_id)
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect_err("cross-company manager must be rejected");
    assert_eq!(database_code(&tenant_error).as_deref(), Some("23503"));

    let identity_error = sqlx::query("UPDATE company_agents SET company_id=$1 WHERE id=$2")
        .bind(other_company_id)
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect_err("agent tenant identity must be immutable");
    assert_eq!(database_code(&identity_error).as_deref(), Some("23514"));

    let mut corrupt_tx = pool.begin().await.expect("begin agent cache corruption");
    sqlx::query("ALTER TABLE company_agents DISABLE TRIGGER company_agents_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable agent event trigger");
    sqlx::query("UPDATE company_agents SET title='corrupt-cache' WHERE id=$1")
        .bind(agent_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt agent projection");
    sqlx::query("ALTER TABLE company_agents ENABLE TRIGGER company_agents_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore agent event trigger");
    corrupt_tx.commit().await.expect("commit agent corruption");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_agent_projection_drift($1) WHERE agent_id=$2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("read corrupted agent drift");
    assert!(drift.0);
    assert_eq!(drift.1, "snapshot_mismatch");
}

#[sqlx::test(migrations = "./migrations")]
async fn agent_delete_is_tombstoned_and_retry_identity_is_append_only(pool: PgPool) {
    let company_id = seed_company(&pool, "agent-delete").await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'worker','worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create worker");

    let mut first_tx = pool.begin().await.expect("begin first command");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','agent-command-1',true)")
        .execute(&mut *first_tx)
        .await
        .expect("set idempotency key");
    sqlx::query("UPDATE company_agents SET title='first' WHERE id=$1")
        .bind(agent_id)
        .execute(&mut *first_tx)
        .await
        .expect("append first command");
    first_tx.commit().await.expect("commit first command");

    let mut retry_tx = pool.begin().await.expect("begin retry command");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','agent-command-1',true)")
        .execute(&mut *retry_tx)
        .await
        .expect("set retry idempotency key");
    let duplicate = sqlx::query("UPDATE company_agents SET title='second' WHERE id=$1")
        .bind(agent_id)
        .execute(&mut *retry_tx)
        .await
        .expect_err("duplicate command identity must fail closed");
    assert_eq!(database_code(&duplicate).as_deref(), Some("23505"));
    retry_tx
        .rollback()
        .await
        .expect("rollback duplicate command");

    let title: String = sqlx::query_scalar("SELECT title FROM company_agents WHERE id=$1")
        .bind(agent_id)
        .fetch_one(&pool)
        .await
        .expect("read preserved projection");
    assert_eq!(title, "first");

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agent_events WHERE company_id=$1 AND agent_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("read immutable event id");
    let mutation = sqlx::query("UPDATE company_agent_events SET reason='tampered' WHERE id=$1")
        .bind(event_id)
        .execute(&pool)
        .await
        .expect_err("agent event history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    sqlx::query("DELETE FROM company_agents WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("append deletion tombstone");
    let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_agent($1,$2)",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted agent");
    assert!(replay.0.is_none());
    assert_eq!(replay.1, 3);
    assert!(replay.2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_agent_projection_drift($1) WHERE agent_id=$2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("read deleted-agent drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "deleted_in_sync");
}

#[sqlx::test(migrations = "./migrations")]
async fn agent_checkpoint_rejects_stale_cache_and_repair_is_idempotent(pool: PgPool) {
    let company_id = seed_company(&pool, "agent-checkpoint").await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,title) VALUES($1,'worker','worker','canonical') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create worker");
    sqlx::query("UPDATE company_agents SET title='canonical-v2' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("append agent history");

    let checkpoint_request = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'agent',$2,$3)")
            .bind(company_id)
            .bind(agent_id)
            .bind(checkpoint_request)
            .fetch_one(&pool)
            .await
            .expect("record agent checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let current: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_current_replay_checkpoint($1,'agent',$2)",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("read current agent checkpoint");
    assert_eq!(current.0 .0["title"], "canonical-v2");
    assert_eq!(current.1, 2);
    assert!(!current.2);

    let mut corrupt_tx = pool
        .begin()
        .await
        .expect("begin agent checkpoint corruption");
    sqlx::query("ALTER TABLE company_agents DISABLE TRIGGER company_agents_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable agent event trigger");
    sqlx::query("UPDATE company_agents SET title='corrupt-cache' WHERE id=$1")
        .bind(agent_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt cached agent");
    sqlx::query("ALTER TABLE company_agents ENABLE TRIGGER company_agents_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore agent event trigger");
    corrupt_tx.commit().await.expect("commit cached corruption");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'agent',$2,$3)")
            .bind(company_id)
            .bind(agent_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair agent projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let title: String = sqlx::query_scalar("SELECT title FROM company_agents WHERE id=$1")
        .bind(agent_id)
        .fetch_one(&pool)
        .await
        .expect("read repaired agent");
    assert_eq!(title, "canonical-v2");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agent_events WHERE company_id=$1 AND agent_id=$2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("count agent events after repair");
    assert_eq!(event_count, 2);

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'agent',$2,$3)")
            .bind(company_id)
            .bind(agent_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("retry agent repair");
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE company_agents SET title='canonical-v3' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("append post-checkpoint history");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id FROM company_current_replay_checkpoint($1,'agent',$2)",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_optional(&pool)
    .await
    .expect("read stale agent checkpoint");
    assert!(stale.is_none());
}
