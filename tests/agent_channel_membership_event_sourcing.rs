//! Immutable replay coverage for channel-scoped agent/human/service membership.
//!
//! `agent_channel_members` remains the access-check projection. The canonical
//! stream stores the complete membership set after each change; message bodies
//! and principal authority are deliberately outside this aggregate.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!(
            "channel-membership-events-{label}-{}",
            Uuid::new_v4()
        ))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_channel(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_channels(company_id,kind,name,created_by)
         VALUES($1,'named','ops-room','owner-1') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("agent channel")
}

async fn add_member(
    pool: &PgPool,
    company_id: Uuid,
    channel_id: Uuid,
    principal: &str,
    principal_kind: &str,
    added_by: &str,
) {
    sqlx::query(
        "INSERT INTO agent_channel_members(
             company_id,channel_id,principal,principal_kind,added_by
         ) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(principal)
    .bind(principal_kind)
    .bind(added_by)
    .execute(pool)
    .await
    .expect("channel member");
}

#[sqlx::test(migrations = "./migrations")]
async fn channel_membership_replays_checkpoints_and_anchors(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let channel_id = seed_channel(&pool, company_id).await;
    add_member(
        &pool,
        company_id,
        channel_id,
        "agent-1",
        "company_agent",
        "owner-1",
    )
    .await;
    add_member(&pool, company_id, channel_id, "human-1", "human", "owner-1").await;

    let duplicate = sqlx::query(
        "INSERT INTO agent_channel_members(
             company_id,channel_id,principal,principal_kind,added_by
         ) VALUES($1,$2,'agent-1','company_agent','owner-1') ON CONFLICT DO NOTHING",
    )
    .bind(company_id)
    .bind(channel_id)
    .execute(&pool)
    .await
    .expect("duplicate membership is idempotent");
    assert_eq!(duplicate.rows_affected(), 0);

    sqlx::query(
        "UPDATE agent_channel_members SET added_by='owner-2', principal_kind='service'
          WHERE company_id=$1 AND channel_id=$2 AND principal='agent-1'",
    )
    .bind(company_id)
    .bind(channel_id)
    .execute(&pool)
    .await
    .expect("membership transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_agent_channel_membership($1,$2)",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("channel membership replay");
    assert_eq!(replay.1, 4);
    assert!(!replay.2);
    let members = replay.0 .0["members"].as_array().expect("members array");
    assert_eq!(members.len(), 2);
    assert_eq!(members[0]["principal"], "agent-1");
    assert_eq!(members[0]["principal_kind"], "service");
    assert_eq!(members[0]["added_by"], "owner-2");
    assert_eq!(members[1]["principal"], "human-1");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_agent_channel_membership_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("channel membership drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_replay_checkpoint(
            $1,'agent_channel_membership',$2,$3)",
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("channel membership checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 4);

    let head: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_export_event_stream_head(
            $1,'agent_channel_membership',$2)",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("channel membership stream head");
    assert_eq!(head.0["aggregate_kind"], "agent_channel_membership");
    assert_eq!(head.0["aggregate_version"], 4);
    assert_eq!(head.0["event_count"], 4);
    assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'agent_channel_membership','agent_channel_membership_changed.v1',1,
            'company_replay_agent_channel_membership','baseline',NULL,NULL,
            'migration:20260810173000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent channel-membership schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
            $1,'agent_channel_membership',$2,$3,
            'test-channel-membership','membership/0001',$4)",
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-channel-membership",
        "reference": "membership/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "agent_channel_membership",
        "aggregate_id": channel_id.to_string(),
        "aggregate_version": head.0["aggregate_version"],
        "event_count": head.0["event_count"],
        "source_event_id": head.0["source_event_id"],
        "head_hash": head.0["head_hash"],
        "proof": {"signature": "test-membership-proof"}
    })))
    .fetch_one(&pool)
    .await
    .expect("channel membership external anchor");
    let anchor_id: Uuid = anchored.0["anchor_id"]
        .as_str()
        .expect("anchor id")
        .parse()
        .expect("anchor UUID");
    let verification: (bool, String) = sqlx::query_as(
        "SELECT valid,verification_kind FROM company_verify_event_stream_anchor($1)",
    )
    .bind(anchor_id)
    .fetch_one(&pool)
    .await
    .expect("verify channel membership anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn channel_membership_repair_is_projection_only_and_tombstones_survive(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let channel_id = seed_channel(&pool, company_id).await;
    add_member(
        &pool,
        company_id,
        channel_id,
        "agent-1",
        "company_agent",
        "owner-1",
    )
    .await;
    add_member(&pool, company_id, channel_id, "human-1", "human", "owner-1").await;

    let mutation = sqlx::query(
        "UPDATE company_agent_channel_membership_events SET actor='forged'
          WHERE company_id=$1 AND channel_id=$2",
    )
    .bind(company_id)
    .bind(channel_id)
    .execute(&pool)
    .await
    .expect_err("channel membership history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query("ALTER TABLE agent_channel_members DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable membership triggers");
    sqlx::query(
        "UPDATE agent_channel_members SET principal_kind='service', added_by='forged'
          WHERE company_id=$1 AND channel_id=$2 AND principal='human-1'",
    )
    .bind(company_id)
    .bind(channel_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt membership projection");
    sqlx::query("ALTER TABLE agent_channel_members ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore membership triggers");
    corrupt_tx
        .commit()
        .await
        .expect("commit membership corruption");

    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_agent_channel_membership_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("membership projection drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_rebuild_projection(
            $1,'agent_channel_membership',$2,$3)",
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("repair membership projection");
    assert_eq!(repaired.0["idempotent"], false);
    assert_eq!(repaired.0["aggregate_version"], 3);

    let repaired_member: (String, String) = sqlx::query_as(
        "SELECT principal_kind,added_by FROM agent_channel_members
          WHERE company_id=$1 AND channel_id=$2 AND principal='human-1'",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("repaired membership projection");
    assert_eq!(repaired_member, ("human".to_owned(), "owner-1".to_owned()));

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agent_channel_membership_events
          WHERE company_id=$1 AND channel_id=$2",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("membership event count");
    assert_eq!(event_count, 3, "repair must not append a history event");

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection(
            $1,'agent_channel_membership',$2,$3)",
    )
    .bind(other_company)
    .bind(channel_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant membership repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM agent_channels WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(channel_id)
        .execute(&pool)
        .await
        .expect("channel tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_agent_channel_membership($1,$2)",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("membership tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 4);
    assert!(deleted.2);

    let tombstone_drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_agent_channel_membership_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(channel_id)
    .fetch_one(&pool)
    .await
    .expect("membership tombstone drift");
    assert_eq!(tombstone_drift, (false, "deleted_in_sync".to_owned()));
}
