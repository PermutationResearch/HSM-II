//! Agent snapshots carry explicit tenant/aggregate identity in v2 while
//! replay still exposes the historical business payload shape.

use serde_json::Value;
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
        .bind(format!("agent-identity-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn agent_v2_identity_replays_and_mixed_v1_history_is_normalized(pool: PgPool) {
    let company_id = seed_company(&pool, "mixed").await;
    let agent_id = Uuid::new_v4();

    // Simulate a pre-identity historical baseline.  This deliberately
    // bypasses only the projection's baseline trigger; the event provenance
    // trigger and all v1 table constraints remain active.
    let mut legacy_tx = pool.begin().await.expect("legacy transaction");
    sqlx::query(
        "ALTER TABLE company_agents DISABLE TRIGGER company_agents_event_baseline_before_insert",
    )
    .execute(&mut *legacy_tx)
    .await
    .expect("disable baseline trigger for legacy fixture");
    sqlx::query(
        "INSERT INTO company_agents(id,company_id,name,role,title,status)
         VALUES($1,$2,'legacy-worker','worker','Legacy','active')",
    )
    .bind(agent_id)
    .bind(company_id)
    .execute(&mut *legacy_tx)
    .await
    .expect("legacy projection");
    sqlx::query(
        "INSERT INTO company_agent_events(
             company_id,agent_id,aggregate_version,event_type,schema_version,
             snapshot,actor
         )
         SELECT company_id,id,1,'agent_baseline.v1',1,
                public.company_agent_snapshot_from_values(
                    name,role,title,capabilities,reports_to,adapter_type,
                    adapter_config,budget_monthly_cents,briefing,status,sort_order
                ),
                'legacy-fixture'
           FROM company_agents
          WHERE id=$1",
    )
    .bind(agent_id)
    .execute(&mut *legacy_tx)
    .await
    .expect("legacy baseline event");
    sqlx::query(
        "ALTER TABLE company_agents ENABLE TRIGGER company_agents_event_baseline_before_insert",
    )
    .execute(&mut *legacy_tx)
    .await
    .expect("restore baseline trigger");
    legacy_tx.commit().await.expect("legacy commit");

    sqlx::query("UPDATE company_agents SET title='Identity-aware' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("append v2 transition");

    let event_types: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM company_agent_events
         WHERE company_id=$1 AND agent_id=$2 ORDER BY aggregate_version",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_all(&pool)
    .await
    .expect("event types");
    assert_eq!(event_types, ["agent_baseline.v1", "agent_changed.v2"]);

    let v2_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_agent_events
         WHERE company_id=$1 AND agent_id=$2 AND schema_version=2",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("v2 snapshot");
    assert_eq!(v2_snapshot.0["company_id"], company_id.to_string());
    assert_eq!(v2_snapshot.0["agent_id"], agent_id.to_string());

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_agent($1,$2)",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("mixed-history replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["title"], "Identity-aware");
    assert!(replay.0 .0.get("company_id").is_none());
    assert!(replay.0 .0.get("agent_id").is_none());
}

#[sqlx::test(migrations = "./migrations")]
async fn forged_agent_v2_snapshot_identity_is_rejected(pool: PgPool) {
    let company_id = seed_company(&pool, "forged").await;
    let foreign_company_id = seed_company(&pool, "foreign").await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'worker','worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("agent");

    let forged_snapshot = serde_json::json!({
        "company_id": foreign_company_id,
        "agent_id": agent_id,
        "name": "worker",
        "role": "worker",
        "title": null,
        "capabilities": null,
        "reports_to": null,
        "adapter_type": null,
        "adapter_config": {},
        "budget_monthly_cents": null,
        "briefing": null,
        "status": "active",
        "sort_order": 0
    });
    let valid_snapshot = serde_json::json!({
        "company_id": company_id,
        "agent_id": agent_id,
        "name": "worker-v2",
        "role": "worker",
        "title": null,
        "capabilities": null,
        "reports_to": null,
        "adapter_type": null,
        "adapter_config": {},
        "budget_monthly_cents": null,
        "briefing": null,
        "status": "active",
        "sort_order": 0
    });

    let rejected = sqlx::query(
        "INSERT INTO company_agent_events(
             company_id,agent_id,aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,2,'agent_changed.v2',2,$3,$4,'forged')",
    )
    .bind(company_id)
    .bind(agent_id)
    .bind(SqlxJson(forged_snapshot))
    .bind(SqlxJson(valid_snapshot))
    .execute(&pool)
    .await
    .expect_err("foreign v2 identity must fail closed");
    assert_eq!(database_code(&rejected).as_deref(), Some("23514"));
}
