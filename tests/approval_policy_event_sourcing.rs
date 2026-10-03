//! Immutable replay contract for approval requests and the autonomy and
//! LLM-gateway policies (migration 20261001050000).
//!
//! Baselines for rows that existed before the migration cannot be seeded from
//! a `#[sqlx::test]` (the whole chain runs first); that path is proven by
//! `scripts/approval-policy-event-sourcing-proof.sh`.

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
        .bind(format!("approval-policy-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_approval(pool: &PgPool, company_id: Uuid, subject_id: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_approval_requests(
             company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
             request_payload,policy_reason,status,requested_by,expires_at
         ) VALUES($1,'agent_tool_calls','high','tool_call','tool_call',$2,
                  $3,'tool policy requires human approval','pending','agent:requester',
                  clock_timestamp() + interval '1 hour')
         RETURNING id",
    )
    .bind(company_id)
    .bind(subject_id)
    .bind(SqlxJson(
        json!({"tool_name": "probe", "summary": "bounded"}),
    ))
    .fetch_one(pool)
    .await
    .expect("approval request")
}

async fn event_trail(
    pool: &PgPool,
    table: &str,
    id_column: &str,
    aggregate_id: Uuid,
) -> Vec<String> {
    sqlx::query_scalar(&format!(
        "SELECT aggregate_version||':'||event_type||':'||actor
           FROM {table} WHERE {id_column}=$1 ORDER BY aggregate_version"
    ))
    .bind(aggregate_id)
    .fetch_all(pool)
    .await
    .expect("event trail")
}

async fn upsert_autonomy(pool: &PgPool, company_id: Uuid, kill_switch: bool, updated_by: &str) {
    // The admission_control.rs writer shape.
    sqlx::query(
        "INSERT INTO company_autonomy_policies
             (company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd,updated_by,updated_at)
         VALUES($1,true,$2,3,10,$3,now())
         ON CONFLICT(company_id) DO UPDATE SET
             autonomy_enabled=excluded.autonomy_enabled,
             kill_switch=excluded.kill_switch,
             max_concurrent_runs=excluded.max_concurrent_runs,
             daily_budget_usd=excluded.daily_budget_usd,
             updated_by=excluded.updated_by,
             updated_at=now()",
    )
    .bind(company_id)
    .bind(kill_switch)
    .bind(updated_by)
    .execute(pool)
    .await
    .expect("autonomy policy upsert");
}

#[sqlx::test(migrations = "./migrations")]
async fn approval_request_replays_checkpoints_and_anchors(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let approval_id = seed_approval(&pool, company_id, "key-replay").await;

    sqlx::query("UPDATE company_approval_requests SET updated_at=clock_timestamp() WHERE id=$1")
        .bind(approval_id)
        .execute(&pool)
        .await
        .expect("updated_at-only write");
    sqlx::query(
        "UPDATE company_approval_requests
            SET status='approved', decided_by='owner:alice', decided_at=clock_timestamp(),
                updated_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(approval_id)
    .execute(&pool)
    .await
    .expect("approval decision");

    assert_eq!(
        event_trail(
            &pool,
            "company_approval_request_events",
            "approval_request_id",
            approval_id
        )
        .await,
        vec![
            "1:approval_request_baseline.v1:agent:requester".to_owned(),
            "2:approval_request_changed.v1:owner:alice".to_owned(),
        ],
        "an updated_at-only write must not append; actors come from requested_by then decided_by"
    );

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_approval_request($1,$2)",
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("approval replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["status"], "approved");
    assert_eq!(replay.0 .0["decided_by"], "owner:alice");
    assert!(
        replay.0 .0.get("updated_at").is_none(),
        "updated_at is not an authority fact"
    );
    assert!(
        replay.0 .0["expires_at"]
            .as_str()
            .is_some_and(|value| value.ends_with('Z')),
        "timestamps are normalized to UTC"
    );

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_approval_request_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("approval drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'approval_request',$2,$3)")
            .bind(company_id)
            .bind(approval_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("approval checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);
    let current: i64 = sqlx::query_scalar(
        "SELECT aggregate_version FROM company_current_replay_checkpoint($1,'approval_request',$2)",
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("current approval checkpoint");
    assert_eq!(current, 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'approval_request',$2)")
            .bind(company_id)
            .bind(approval_id)
            .fetch_one(&pool)
            .await
            .expect("approval head");
    assert_eq!(head.0["aggregate_kind"], "approval_request");
    assert_eq!(head.0["event_count"], 2);
    assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'approval_request','approval_request_changed.v1',1,
            'company_replay_approval_request','baseline',NULL,NULL,
            'migration:20261001050000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent approval schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let receipt = json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-approval-request",
        "reference": "approval-request/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "approval_request",
        "aggregate_id": approval_id.to_string(),
        "aggregate_version": head.0["aggregate_version"],
        "event_count": head.0["event_count"],
        "source_event_id": head.0["source_event_id"],
        "head_hash": head.0["head_hash"],
        "proof": {"signature": "test-proof"}
    });
    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
             $1,'approval_request',$2,$3,'test-approval-request','approval-request/0001',$4)",
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(receipt))
    .fetch_one(&pool)
    .await
    .expect("approval anchor");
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
    .expect("verify approval anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn approval_request_history_rejects_mutation_and_repairs_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let approval_id = seed_approval(&pool, company_id, "key-repair").await;

    let mutation = sqlx::query(
        "UPDATE company_approval_request_events SET actor='forged' WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("approval events must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));
    let deletion = sqlx::query("DELETE FROM company_approval_request_events WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect_err("approval events must refuse a direct DELETE");
    assert_eq!(database_code(&deletion).as_deref(), Some("23514"));

    sqlx::query(
        "ALTER TABLE company_approval_requests DISABLE TRIGGER company_approval_requests_event_before_update",
    )
    .execute(&pool)
    .await
    .expect("disable approval trigger");
    sqlx::query(
        "UPDATE company_approval_requests SET status='approved',decided_by='forged' WHERE id=$1",
    )
    .bind(approval_id)
    .execute(&pool)
    .await
    .expect("corrupt approval projection");
    sqlx::query(
        "ALTER TABLE company_approval_requests ENABLE TRIGGER company_approval_requests_event_before_update",
    )
    .execute(&pool)
    .await
    .expect("restore approval trigger");

    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_approval_request_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("approval drift after corruption");
    assert_eq!(drift, "snapshot_mismatch");

    let blocked = sqlx::query("UPDATE company_approval_requests SET status='consumed' WHERE id=$1")
        .bind(approval_id)
        .execute(&pool)
        .await
        .expect_err("a writer on a drifted projection must fail closed");
    assert_eq!(database_code(&blocked).as_deref(), Some("23514"));

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'approval_request',$2,$3)")
            .bind(company_id)
            .bind(approval_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair approval");
    assert_eq!(repaired.0["idempotent"], false);
    let state: (String, Option<String>) = sqlx::query_as(
        "SELECT status,decided_by FROM company_approval_requests WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("repaired approval");
    assert_eq!(state, ("pending".to_owned(), None));

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'approval_request',$2,$3)",
    )
    .bind(other_company)
    .bind(approval_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant approval repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM company_approval_requests WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(approval_id)
        .execute(&pool)
        .await
        .expect("approval tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_approval_request($1,$2)",
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("approval tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 2);
    assert!(deleted.2);
}

#[sqlx::test(migrations = "./migrations")]
async fn policies_record_versioned_history_and_dispatch(pool: PgPool) {
    let company_id = seed_company(&pool, "policies").await;

    upsert_autonomy(&pool, company_id, false, "owner:one").await;
    upsert_autonomy(&pool, company_id, false, "owner:one").await;
    upsert_autonomy(&pool, company_id, true, "owner:two").await;
    let mut tx = pool.begin().await.expect("policy transaction");
    sqlx::query("SET LOCAL hsm.policy_event_actor = 'policy-admin'")
        .execute(&mut *tx)
        .await
        .expect("policy actor");
    sqlx::query("UPDATE company_autonomy_policies SET max_concurrent_runs=1 WHERE company_id=$1")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("autonomy change under explicit actor");
    tx.commit().await.expect("commit policy change");

    assert_eq!(
        event_trail(
            &pool,
            "company_autonomy_policy_events",
            "aggregate_id",
            company_id
        )
        .await,
        vec![
            "1:autonomy_policy_baseline.v1:owner:one".to_owned(),
            "2:autonomy_policy_changed.v1:owner:two".to_owned(),
            "3:autonomy_policy_changed.v1:policy-admin".to_owned(),
        ],
        "an identical re-upsert must not append; the explicit actor setting wins over updated_by"
    );

    sqlx::query(
        "INSERT INTO company_llm_gateway_policy(company_id,llm_kill_switch,daily_spend_cap_usd)
         VALUES($1,false,1.5)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("gateway policy");
    sqlx::query("UPDATE company_llm_gateway_policy SET updated_at=now() WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("gateway updated_at-only write");
    sqlx::query(
        "UPDATE company_llm_gateway_policy
            SET llm_kill_switch=true, agent_default_monthly_budget_cents=900
          WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("gateway change");

    let gateway: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_gateway_policy($1,$1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("gateway replay");
    assert_eq!(gateway.1, 2, "the updated_at-only write must not append");
    assert_eq!(gateway.0 .0["llm_kill_switch"], true);
    assert_eq!(gateway.0 .0["agent_default_monthly_budget_cents"], 900);

    for kind in ["autonomy_policy", "gateway_policy"] {
        let drift: String = sqlx::query_scalar(&format!(
            "SELECT drift_kind FROM company_{kind}_projection_drift($1,$1)"
        ))
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("policy drift");
        assert_eq!(drift, "in_sync", "{kind}");

        let head: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_export_event_stream_head($1,$2,$1)")
                .bind(company_id)
                .bind(kind)
                .fetch_one(&pool)
                .await
                .expect("policy head");
        assert_eq!(head.0["aggregate_kind"], kind);

        let checkpoint: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,$2,$1,$3)")
                .bind(company_id)
                .bind(kind)
                .bind(Uuid::new_v4())
                .fetch_one(&pool)
                .await
                .expect("policy checkpoint");
        assert_eq!(
            checkpoint.0["aggregate_version"], head.0["aggregate_version"],
            "{kind}"
        );

        let repaired: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_rebuild_projection($1,$2,$1,$3)")
                .bind(company_id)
                .bind(kind)
                .bind(Uuid::new_v4())
                .fetch_one(&pool)
                .await
                .expect("policy repair");
        assert_eq!(repaired.0["aggregate_kind"], kind);

        let unseeded = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_export_event_stream_head($1,$2,$3)",
        )
        .bind(company_id)
        .bind(kind)
        .bind(Uuid::new_v4())
        .fetch_one(&pool)
        .await
        .expect_err("a singleton policy stream is keyed by company_id");
        assert_eq!(database_code(&unseeded).as_deref(), Some("P0002"), "{kind}");
    }

    sqlx::query("DELETE FROM company_autonomy_policies WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("autonomy tombstone");
    let recreated = sqlx::query("INSERT INTO company_autonomy_policies(company_id) VALUES($1)")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect_err("a tombstoned singleton stream cannot be silently restarted");
    assert_eq!(database_code(&recreated).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn company_erasure_cascades_through_approval_and_policy_streams(pool: PgPool) {
    let company_id = seed_company(&pool, "erasure").await;
    let approval_id = seed_approval(&pool, company_id, "key-erasure").await;
    sqlx::query(
        "UPDATE company_approval_requests SET status='rejected',decided_by='owner' WHERE id=$1",
    )
    .bind(approval_id)
    .execute(&pool)
    .await
    .expect("approval decision");
    upsert_autonomy(&pool, company_id, true, "owner").await;
    sqlx::query(
        "INSERT INTO company_llm_gateway_policy(company_id,llm_kill_switch) VALUES($1,true)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("gateway policy");

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company erasure must cascade through append-only streams");

    for table in [
        "company_approval_request_events",
        "company_autonomy_policy_events",
        "company_gateway_policy_events",
        "company_approval_requests",
        "company_autonomy_policies",
        "company_llm_gateway_policy",
    ] {
        let remaining: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("count after erasure");
        assert_eq!(remaining, 0, "{table} kept rows after company erasure");
    }
}
