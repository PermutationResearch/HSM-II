//! Contract coverage for routine-definition and routine-run history.
//!
//! Routine secrets are intentionally absent from canonical snapshots. The
//! ledger stores a digest and repairs preserve the live secret projection.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("routine-events-{label}-{}", Uuid::new_v4()))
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

async fn seed_routine(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_routines(
               company_id, slug, name, description, schedule, trigger_config,
               env, secrets, coalescing, actions
           ) VALUES($1,'nightly','Nightly routine','run nightly',$2,$3,$4,$5,$6,$7)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!({"cron":"0 2 * * *"})))
    .bind(SqlxJson(json!({"kind":"schedule"})))
    .bind(SqlxJson(json!({"region":"test"})))
    .bind(SqlxJson(
        json!({"github_token":"supersecret","username":"alice"}),
    ))
    .bind(SqlxJson(json!({"key":"wake-1"})))
    .bind(SqlxJson(json!([{"type":"wake"}])))
    .fetch_one(pool)
    .await
    .expect("routine")
}

async fn seed_routine_run(pool: &PgPool, company_id: Uuid, routine_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_routine_runs(
               company_id, routine_id, status, env_snapshot, coalescing_key, receipt, started_at
           ) VALUES($1,$2,'running',$3,'wake-1',$4,clock_timestamp())
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(routine_id)
    .bind(SqlxJson(json!({"region":"test","api_token":"run-secret"})))
    .bind(SqlxJson(json!({"wake_id":"wake-1","message":"started"})))
    .fetch_one(pool)
    .await
    .expect("routine run")
}

#[sqlx::test(migrations = "./migrations")]
async fn routines_and_runs_replay_redact_checkpoint_and_anchor(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let routine_id = seed_routine(&pool, company_id).await;
    let run_id = seed_routine_run(&pool, company_id, routine_id).await;

    sqlx::query(
        "UPDATE company_routines SET status='paused', name='Nightly v2', updated_at=clock_timestamp() WHERE id=$1",
    )
    .bind(routine_id)
    .execute(&pool)
    .await
    .expect("routine transition");
    sqlx::query("UPDATE company_routine_runs SET status='waiting_approval' WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("routine run transition");

    let routine_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_routine($1,$2)",
    )
    .bind(company_id)
    .bind(routine_id)
    .fetch_one(&pool)
    .await
    .expect("routine replay");
    assert_eq!(routine_replay.1, 2);
    assert!(!routine_replay.2);
    assert_eq!(routine_replay.0 .0["status"], "paused");
    assert_eq!(routine_replay.0 .0["name"], "Nightly v2");
    assert_eq!(routine_replay.0 .0["secrets"]["_redacted"], true);
    assert!(routine_replay.0 .0.to_string().contains("sha256"));
    assert!(!routine_replay.0 .0.to_string().contains("supersecret"));

    let run_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_routine_run($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("routine run replay");
    assert_eq!(run_replay.1, 2);
    assert_eq!(run_replay.0 .0["status"], "waiting_approval");
    assert_eq!(run_replay.0 .0["env_snapshot"]["region"], "test");
    assert_eq!(
        run_replay.0 .0["env_snapshot"]["api_token"]["_redacted"],
        true
    );
    assert!(!run_replay.0 .0.to_string().contains("run-secret"));

    for (kind, aggregate_id) in [("routine", routine_id), ("routine_run", run_id)] {
        let drift: (bool, String) = sqlx::query_as(
            "SELECT has_drift,drift_kind FROM company_routine_projection_drift($1,$2,$3)",
        )
        .bind(kind)
        .bind(company_id)
        .bind(aggregate_id)
        .fetch_one(&pool)
        .await
        .expect("routine drift");
        assert_eq!(drift, (false, "in_sync".to_owned()));

        let checkpoint: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,$2,$3,$4)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .bind(Uuid::new_v4())
                .fetch_one(&pool)
                .await
                .expect("routine checkpoint");
        assert_eq!(checkpoint.0["aggregate_version"], 2);

        let head: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_export_event_stream_head($1,$2,$3)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .fetch_one(&pool)
                .await
                .expect("routine head");
        assert_eq!(head.0["aggregate_kind"], kind);
        assert_eq!(head.0["event_count"], 2);
        assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));
    }

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'routine','routine_changed.v1',1,'company_replay_routine','baseline',NULL,NULL,
            'migration:20260810160000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent routine schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'routine',$2)")
            .bind(company_id)
            .bind(routine_id)
            .fetch_one(&pool)
            .await
            .expect("routine head for anchor");
    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
            $1,'routine',$2,$3,'test-routines','routine/0001',$4)",
    )
    .bind(company_id)
    .bind(routine_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema":"company_os.external_event_stream_anchor.v1",
        "namespace":"test-routines","reference":"routine/0001",
        "company_id":company_id.to_string(),"aggregate_kind":"routine",
        "aggregate_id":routine_id.to_string(),"aggregate_version":head.0["aggregate_version"],
        "event_count":head.0["event_count"],"source_event_id":head.0["source_event_id"],
        "head_hash":head.0["head_hash"],"proof":{"signature":"test"}
    })))
    .fetch_one(&pool)
    .await
    .expect("routine anchor");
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
    .expect("verify routine anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn routine_repairs_preserve_secrets_and_reject_ledger_tampering(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let routine_id = seed_routine(&pool, company_id).await;
    let run_id = seed_routine_run(&pool, company_id, routine_id).await;

    let mut corrupt_tx = pool.begin().await.expect("begin cache corruption");
    sqlx::query("ALTER TABLE company_routines DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable routine triggers");
    sqlx::query("UPDATE company_routines SET status='disabled', name='corrupt' WHERE id=$1")
        .bind(routine_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt routine cache");
    sqlx::query("ALTER TABLE company_routines ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore routine triggers");
    sqlx::query("ALTER TABLE company_routine_runs DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable run triggers");
    sqlx::query("UPDATE company_routine_runs SET status='error' WHERE id=$1")
        .bind(run_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt routine run cache");
    sqlx::query("ALTER TABLE company_routine_runs ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore run triggers");
    corrupt_tx.commit().await.expect("commit cache corruption");

    let routine_repair: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'routine',$2,$3)")
            .bind(company_id)
            .bind(routine_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair routine");
    assert_eq!(routine_repair.0["aggregate_version"], 1);
    assert_eq!(
        routine_repair.0["result"]["secret_projection_preserved"],
        true
    );
    let routine_state: (String, SqlxJson<Value>) =
        sqlx::query_as("SELECT status,secrets FROM company_routines WHERE id=$1")
            .bind(routine_id)
            .fetch_one(&pool)
            .await
            .expect("repaired routine");
    assert_eq!(routine_state.0, "active");
    assert_eq!(routine_state.1 .0["github_token"], "supersecret");

    let run_repair: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'routine_run',$2,$3)")
            .bind(company_id)
            .bind(run_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair routine run");
    assert_eq!(run_repair.0["aggregate_version"], 1);
    let run_status: String =
        sqlx::query_scalar("SELECT status FROM company_routine_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("repaired routine run");
    assert_eq!(run_status, "running");

    for (table, id) in [
        ("company_routine_events", routine_id),
        ("company_routine_run_events", run_id),
    ] {
        let count: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE company_id=$1 AND {}=$2",
            if table == "company_routine_events" {
                "routine_id"
            } else {
                "routine_run_id"
            }
        ))
        .bind(company_id)
        .bind(id)
        .fetch_one(&pool)
        .await
        .expect("canonical event count");
        assert_eq!(count, 1, "repair must not append synthetic events");
    }

    let owner_cross_tenant =
        sqlx::query("INSERT INTO company_routine_runs(company_id,routine_id) VALUES($1,$2)")
            .bind(other_company)
            .bind(routine_id)
            .execute(&pool)
            .await
            .expect_err("routine-run tenant guard");
    assert_eq!(database_code(&owner_cross_tenant).as_deref(), Some("23503"));

    let immutable_slug = sqlx::query("UPDATE company_routines SET slug='renamed' WHERE id=$1")
        .bind(routine_id)
        .execute(&pool)
        .await
        .expect_err("routine slug is immutable");
    assert_eq!(database_code(&immutable_slug).as_deref(), Some("23514"));

    let event_mutation = sqlx::query(
        "UPDATE company_routine_events SET actor='tampered' WHERE company_id=$1 AND routine_id=$2",
    )
    .bind(company_id)
    .bind(routine_id)
    .execute(&pool)
    .await
    .expect_err("routine event ledger append-only");
    assert_eq!(database_code(&event_mutation).as_deref(), Some("23514"));

    let mut tamper_tx = pool.begin().await.expect("begin identity tamper");
    sqlx::query("ALTER TABLE company_routine_events DISABLE TRIGGER USER")
        .execute(&mut *tamper_tx)
        .await
        .expect("disable routine event trigger");
    let forged_id = Uuid::new_v4();
    let identity_error = sqlx::query(
        "UPDATE company_routine_events SET snapshot=jsonb_set(snapshot,'{id}',to_jsonb($3::text),false)
          WHERE company_id=$1 AND routine_id=$2",
    )
    .bind(company_id)
    .bind(routine_id)
    .bind(forged_id.to_string())
    .execute(&mut *tamper_tx)
    .await
    .expect_err("routine event identity check");
    assert_eq!(database_code(&identity_error).as_deref(), Some("23514"));
    tamper_tx
        .rollback()
        .await
        .expect("rollback identity tamper");

    sqlx::query("DELETE FROM company_routine_runs WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("routine-run tombstone");
    let run_deleted: (Option<SqlxJson<Value>>, bool) =
        sqlx::query_as("SELECT snapshot,deleted FROM company_replay_routine_run($1,$2)")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("deleted routine-run replay");
    assert!(run_deleted.0.is_none());
    assert!(run_deleted.1);
}
