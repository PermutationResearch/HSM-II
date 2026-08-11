//! Immutable replay contract for context-budget policy projections.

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
        .bind(format!("context-policy-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_policy(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO context_policies(
             company_id,policy_name,role,workflow_phase,
             foreground_tags,background_tags,discard_tags,
             keep_top_k,chunk_chars,max_tokens,priority,active
         ) VALUES($1,'default-context','operator','planning',$2,$3,$4,6,3200,800,2,true)
         RETURNING id",
    )
    .bind(company_id)
    .bind(vec!["task", "goal"])
    .bind(vec!["memory"])
    .bind(vec!["debug"])
    .fetch_one(pool)
    .await
    .expect("context policy")
}

#[sqlx::test(migrations = "./migrations")]
async fn context_policy_replays_repairs_checkpoints_and_anchors(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let policy_id = seed_policy(&pool, company_id).await;

    sqlx::query(
        "UPDATE context_policies
            SET role='worker', foreground_tags=$2, priority=9, max_tokens=NULL
          WHERE company_id=$1 AND id=$3",
    )
    .bind(company_id)
    .bind(vec!["task", "memory", "evidence"])
    .bind(policy_id)
    .execute(&pool)
    .await
    .expect("context policy transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_context_policy($1,$2)",
    )
    .bind(company_id)
    .bind(policy_id)
    .fetch_one(&pool)
    .await
    .expect("context policy replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["role"], "worker");
    assert_eq!(replay.0 .0["priority"], 9);
    assert!(replay.0 .0["max_tokens"].is_null());

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_context_policy_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(policy_id)
    .fetch_one(&pool)
    .await
    .expect("context policy drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'context_policy',$2,$3)")
            .bind(company_id)
            .bind(policy_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("context policy checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'context_policy',$2)")
            .bind(company_id)
            .bind(policy_id)
            .fetch_one(&pool)
            .await
            .expect("context policy head");
    assert_eq!(head.0["aggregate_kind"], "context_policy");
    assert_eq!(head.0["event_count"], 2);
    assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'context_policy','context_policy_changed.v1',1,
            'company_replay_context_policy','baseline',NULL,NULL,
            'migration:20260810171000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent context-policy schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let receipt = json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-context-policy",
        "reference": "context-policy/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "context_policy",
        "aggregate_id": policy_id.to_string(),
        "aggregate_version": head.0["aggregate_version"],
        "event_count": head.0["event_count"],
        "source_event_id": head.0["source_event_id"],
        "head_hash": head.0["head_hash"],
        "proof": {"signature": "test-proof"}
    });
    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
             $1,'context_policy',$2,$3,'test-context-policy','context-policy/0001',$4)",
    )
    .bind(company_id)
    .bind(policy_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(receipt))
    .fetch_one(&pool)
    .await
    .expect("context policy anchor");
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
    .expect("verify context-policy anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn context_policy_history_rejects_mutation_and_repairs_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let policy_id = seed_policy(&pool, company_id).await;

    let mutation =
        sqlx::query("UPDATE company_context_policy_events SET actor='forged' WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect_err("context-policy events must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    sqlx::query("ALTER TABLE context_policies DISABLE TRIGGER context_policies_before_update")
        .execute(&pool)
        .await
        .expect("disable context-policy trigger");
    sqlx::query("UPDATE context_policies SET role='forged',priority=-9 WHERE id=$1")
        .bind(policy_id)
        .execute(&pool)
        .await
        .expect("corrupt context-policy projection");
    sqlx::query("ALTER TABLE context_policies ENABLE TRIGGER context_policies_before_update")
        .execute(&pool)
        .await
        .expect("restore context-policy trigger");

    let drift: String =
        sqlx::query_scalar("SELECT drift_kind FROM company_context_policy_projection_drift($1,$2)")
            .bind(company_id)
            .bind(policy_id)
            .fetch_one(&pool)
            .await
            .expect("context policy drift after corruption");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'context_policy',$2,$3)")
            .bind(company_id)
            .bind(policy_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair context policy");
    assert_eq!(repaired.0["idempotent"], false);
    let state: (String, i32) =
        sqlx::query_as("SELECT role,priority FROM context_policies WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(policy_id)
            .fetch_one(&pool)
            .await
            .expect("repaired context policy");
    assert_eq!(state, ("operator".to_owned(), 2));

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'context_policy',$2,$3)",
    )
    .bind(other_company)
    .bind(policy_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant context-policy repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM context_policies WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(policy_id)
        .execute(&pool)
        .await
        .expect("context policy tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_context_policy($1,$2)",
    )
    .bind(company_id)
    .bind(policy_id)
    .fetch_one(&pool)
    .await
    .expect("context policy tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 2);
    assert!(deleted.2);
}
