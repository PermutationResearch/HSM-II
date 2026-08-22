//! Contract tests for canonical DRI and agent-squad organization history.
//!
//! Coordination-only memberships (agent channels/shared threads) are
//! intentionally not covered: they remain projections rather than org
//! authority aggregates.

use serde_json::Value;
use sqlx::{
    types::{Json as SqlxJson, Uuid},
    PgPool,
};

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("organization-graph-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_graph(pool: &PgPool, company_id: Uuid) -> (Uuid, Uuid, Uuid, Uuid) {
    let leader_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'leader','operator') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("leader");
    let member_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'member','worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("member agent");
    let dri_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO dri_assignments(
               company_id,dri_key,display_name,agent_ref,domains,authority,
               tenure_kind,paperclip_dri_id
           ) VALUES($1,'quality','Quality DRI','agent:member',$2,$3,
                    'persistent','paperclip-quality')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(vec!["quality".to_owned(), "release".to_owned()])
    .bind(SqlxJson(serde_json::json!({"can_approve":true})))
    .fetch_one(pool)
    .await
    .expect("dri assignment");
    let squad_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agent_squads(
               company_id,slug,name,description,leader_agent_id,routing_policy
           ) VALUES($1,'release','Release Squad','ship safely',$2,$3)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(leader_id)
    .bind(SqlxJson(serde_json::json!({"strategy":"weighted"})))
    .fetch_one(pool)
    .await
    .expect("squad");
    let _squad_member_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agent_squad_members(
               company_id,squad_id,member_agent_id,member_ref,role,routing_weight
           ) VALUES($1,$2,$3,'member-ref','implementer',70)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(squad_id)
    .bind(member_agent_id)
    .fetch_one(pool)
    .await
    .expect("squad member");
    (leader_id, member_agent_id, dri_id, squad_id)
}

#[sqlx::test(migrations = "./migrations")]
async fn organization_graph_replays_complete_snapshots_and_exports(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let (_leader_id, _member_agent_id, dri_id, squad_id) = seed_graph(&pool, company_id).await;
    let squad_member_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agent_squad_members WHERE company_id=$1 AND squad_id=$2",
    )
    .bind(company_id)
    .bind(squad_id)
    .fetch_one(&pool)
    .await
    .expect("squad member id");

    sqlx::query("UPDATE dri_assignments SET display_name='Quality DRI v2' WHERE id=$1")
        .bind(dri_id)
        .execute(&pool)
        .await
        .expect("dri transition");
    sqlx::query("UPDATE company_agent_squads SET routing_policy=$2 WHERE id=$1")
        .bind(squad_id)
        .bind(SqlxJson(serde_json::json!({"strategy":"round_robin"})))
        .execute(&pool)
        .await
        .expect("squad transition");
    sqlx::query("UPDATE company_agent_squad_members SET member_ref='member-ref-v2', role='reviewer' WHERE id=$1")
        .bind(squad_member_id)
        .execute(&pool)
        .await
        .expect("member transition");

    let dri_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_dri_assignment($1,$2)",
    )
    .bind(company_id)
    .bind(dri_id)
    .fetch_one(&pool)
    .await
    .expect("dri replay");
    assert_eq!(dri_replay.1, 2);
    assert!(!dri_replay.2);
    assert_eq!(dri_replay.0 .0["display_name"], "Quality DRI v2");
    assert_eq!(dri_replay.0 .0["paperclip_dri_id"], "paperclip-quality");
    assert_eq!(
        dri_replay.0 .0["domains"],
        serde_json::json!(["quality", "release"])
    );

    let squad_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_agent_squad($1,$2)",
    )
    .bind(company_id)
    .bind(squad_id)
    .fetch_one(&pool)
    .await
    .expect("squad replay");
    assert_eq!(squad_replay.1, 2);
    assert_eq!(
        squad_replay.0 .0["routing_policy"]["strategy"],
        "round_robin"
    );

    let member_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_agent_squad_member($1,$2)",
    )
    .bind(company_id)
    .bind(squad_member_id)
    .fetch_one(&pool)
    .await
    .expect("member replay");
    assert_eq!(member_replay.1, 2);
    assert_eq!(member_replay.0 .0["member_ref"], "member-ref-v2");
    assert_eq!(member_replay.0 .0["role"], "reviewer");

    let map: (String, String, String) = sqlx::query_as(
        "SELECT event_table,aggregate_column,event_prefix FROM company_scheduler_event_mapping('dri_assignment')",
    )
    .fetch_one(&pool)
    .await
    .expect("shared graph mapping");
    assert_eq!(map.0, "company_dri_assignment_events");
    assert_eq!(map.1, "dri_assignment_id");
    assert_eq!(map.2, "dri_assignment");

    for (kind, aggregate_id, expected_version) in [
        ("dri_assignment", dri_id, 2_i64),
        ("agent_squad", squad_id, 2_i64),
        ("agent_squad_member", squad_member_id, 2_i64),
    ] {
        let drift: (bool, String) = sqlx::query_as(
            "SELECT has_drift,drift_kind FROM company_scheduler_projection_drift($1,$2,$3)",
        )
        .bind(kind)
        .bind(company_id)
        .bind(aggregate_id)
        .fetch_one(&pool)
        .await
        .expect("graph drift");
        assert!(!drift.0);
        assert_eq!(drift.1, "in_sync");

        let head: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_export_event_stream_head($1,$2,$3)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .fetch_one(&pool)
                .await
                .expect("graph external head");
        assert_eq!(head.0["aggregate_version"], expected_version);
        assert_eq!(head.0["event_count"], expected_version);
    }

    let registered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_event_schema_registry WHERE aggregate_kind IN ('dri_assignment','agent_squad','agent_squad_member')",
    )
    .fetch_one(&pool)
    .await
    .expect("graph schema registry");
    assert_eq!(registered, 9);
}

#[sqlx::test(migrations = "./migrations")]
async fn organization_graph_checkpoint_repair_is_idempotent_and_forward_only(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let (_leader_id, _member_agent_id, dri_id, squad_id) = seed_graph(&pool, company_id).await;
    let squad_member_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agent_squad_members WHERE company_id=$1 AND squad_id=$2",
    )
    .bind(company_id)
    .bind(squad_id)
    .fetch_one(&pool)
    .await
    .expect("member id");
    sqlx::query("UPDATE dri_assignments SET display_name='canonical-v2' WHERE id=$1")
        .bind(dri_id)
        .execute(&pool)
        .await
        .expect("dri update");
    sqlx::query("UPDATE company_agent_squads SET name='Release v2' WHERE id=$1")
        .bind(squad_id)
        .execute(&pool)
        .await
        .expect("squad update");
    sqlx::query("UPDATE company_agent_squad_members SET role='reviewer' WHERE id=$1")
        .bind(squad_member_id)
        .execute(&pool)
        .await
        .expect("member update");

    for (kind, aggregate_id) in [
        ("dri_assignment", dri_id),
        ("agent_squad", squad_id),
        ("agent_squad_member", squad_member_id),
    ] {
        let checkpoint: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,$2,$3,$4)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .bind(Uuid::new_v4())
                .fetch_one(&pool)
                .await
                .expect("graph checkpoint");
        assert_eq!(checkpoint.0["aggregate_version"], 2);
    }

    sqlx::query(
        "ALTER TABLE dri_assignments DISABLE TRIGGER company_dri_assignments_before_update",
    )
    .execute(&pool)
    .await
    .expect("disable dri trigger");
    sqlx::query("UPDATE dri_assignments SET display_name='corrupt-dri' WHERE id=$1")
        .bind(dri_id)
        .execute(&pool)
        .await
        .expect("corrupt dri projection");
    sqlx::query("ALTER TABLE dri_assignments ENABLE TRIGGER company_dri_assignments_before_update")
        .execute(&pool)
        .await
        .expect("enable dri trigger");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'dri_assignment',$2,$3)")
            .bind(company_id)
            .bind(dri_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair dri projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);
    let display_name: String =
        sqlx::query_scalar("SELECT display_name FROM dri_assignments WHERE id=$1")
            .bind(dri_id)
            .fetch_one(&pool)
            .await
            .expect("repaired dri");
    assert_eq!(display_name, "canonical-v2");

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'dri_assignment',$2,$3)")
            .bind(company_id)
            .bind(dri_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("idempotent graph repair");
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE dri_assignments SET display_name='canonical-v3' WHERE id=$1")
        .bind(dri_id)
        .execute(&pool)
        .await
        .expect("post-checkpoint update");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id FROM company_current_replay_checkpoint($1,'dri_assignment',$2)",
    )
    .bind(company_id)
    .bind(dri_id)
    .fetch_optional(&pool)
    .await
    .expect("stale graph checkpoint");
    assert!(stale.is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn organization_graph_guards_provenance_and_tombstones_fail_closed(pool: PgPool) {
    let company_id = seed_company(&pool, "guards").await;
    let other_company_id = seed_company(&pool, "other").await;
    let foreign_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'foreign','worker') RETURNING id",
    )
    .bind(other_company_id)
    .fetch_one(&pool)
    .await
    .expect("foreign agent");
    let squad_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agent_squads(company_id,slug,name) VALUES($1,'guarded','Guarded') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("guarded squad");
    let leader_error = sqlx::query(
        "INSERT INTO company_agent_squads(company_id,slug,name,leader_agent_id) VALUES($1,'bad-leader','Bad',$2)",
    )
    .bind(company_id)
    .bind(foreign_agent_id)
    .execute(&pool)
    .await
    .expect_err("cross-company leader must fail");
    assert_eq!(database_code(&leader_error).as_deref(), Some("23503"));

    let member_error = sqlx::query(
        "INSERT INTO company_agent_squad_members(company_id,squad_id,member_agent_id) VALUES($1,$2,$3)",
    )
    .bind(other_company_id)
    .bind(squad_id)
    .bind(foreign_agent_id)
    .execute(&pool)
    .await
    .expect_err("cross-company squad must fail");
    assert_eq!(database_code(&member_error).as_deref(), Some("23503"));

    let dri_id: Uuid = sqlx::query_scalar(
        "INSERT INTO dri_assignments(company_id,dri_key,display_name,agent_ref) VALUES($1,'immutable','Immutable','agent:x') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("immutable dri");
    let key_error = sqlx::query("UPDATE dri_assignments SET dri_key='forged' WHERE id=$1")
        .bind(dri_id)
        .execute(&pool)
        .await
        .expect_err("dri key must be immutable");
    assert_eq!(database_code(&key_error).as_deref(), Some("23514"));

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_dri_assignment_events WHERE company_id=$1 AND dri_assignment_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(dri_id)
    .fetch_one(&pool)
    .await
    .expect("dri event");
    let mutation =
        sqlx::query("UPDATE company_dri_assignment_events SET reason='tampered' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("dri event ledger is immutable");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let mut tx = pool.begin().await.expect("provenance transaction");
    sqlx::query("SELECT set_config('hsm.event_causation_id',$1,true)")
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *tx)
        .await
        .expect("causation setting");
    sqlx::query("SELECT set_config('hsm.event_correlation_id',$1,true)")
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *tx)
        .await
        .expect("correlation setting");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','dri-command-1',true)")
        .execute(&mut *tx)
        .await
        .expect("idempotency setting");
    sqlx::query("UPDATE dri_assignments SET display_name='provenance update' WHERE id=$1")
        .bind(dri_id)
        .execute(&mut *tx)
        .await
        .expect("provenance update");
    tx.commit().await.expect("provenance commit");
    let provenance: (Option<Uuid>, Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT causation_id,correlation_id,idempotency_key FROM company_dri_assignment_events WHERE company_id=$1 AND dri_assignment_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(dri_id)
    .fetch_one(&pool)
    .await
    .expect("event provenance");
    assert!(provenance.0.is_some());
    assert!(provenance.1.is_some());
    assert_eq!(provenance.2.as_deref(), Some("dri-command-1"));

    sqlx::query("DELETE FROM dri_assignments WHERE id=$1")
        .bind(dri_id)
        .execute(&pool)
        .await
        .expect("dri tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_dri_assignment($1,$2)",
    )
    .bind(company_id)
    .bind(dri_id)
    .fetch_one(&pool)
    .await
    .expect("deleted dri replay");
    assert!(deleted.0.is_none());
    assert!(deleted.2);
    assert_eq!(deleted.1, 3);
}
