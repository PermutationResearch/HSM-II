//! Contract coverage for the append-only scheduler/liveness projections.
//!
//! The three operational tables remain mutable caches. Their complete rows are
//! captured by database triggers, replayed deterministically, and repaired only
//! through the shared privileged projection boundary.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("scheduler-events-{}", Uuid::new_v4()))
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

#[sqlx::test(migrations = "./migrations")]
async fn scheduler_and_liveness_rows_replay_repair_export_and_tombstone(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let job_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO automation_jobs(
               company_id, kind, status, payload, attempts, max_attempts,
               next_run_at, idempotency_key
           ) VALUES($1,'demo','pending',$2,0,3,now(),'job-idem')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(serde_json::json!({"task_id":"redacted-ref"})))
    .fetch_one(&pool)
    .await
    .expect("automation job baseline");
    let daemon_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_daemons(
               company_id, device_id, agent_ref, host, platform, detected_clis,
               poll_interval_secs, status, daemon_version, metadata,
               execution_backend, execution_endpoint
           ) VALUES($1,'device-a','agent-a','host','macos',$2,5,'online','v1',$3,
                    'local','http://127.0.0.1:8090')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(serde_json::json!(["codex"])))
    .bind(SqlxJson(serde_json::json!({"region":"test"})))
    .fetch_one(&pool)
    .await
    .expect("daemon baseline");
    let subscription_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_trigger_subscriptions(
               company_id, connector_key, provider_key, account_ref, event_type,
               trigger_kind, filter_spec, action_type, action_payload,
               target_session_key, status, created_by
           ) VALUES($1,'github','github','account-a','push','webhook',$2,
                    'wake',$3,'session-a','active','test')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(serde_json::json!({"branch":"main"})))
    .bind(SqlxJson(serde_json::json!({"daemon_id":"daemon-a"})))
    .fetch_one(&pool)
    .await
    .expect("subscription baseline");

    sqlx::query(
        "UPDATE automation_jobs SET status='running', attempts=1, updated_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(job_id)
    .execute(&pool)
    .await
    .expect("job transition");
    sqlx::query(
        "UPDATE runtime_daemons SET status='idle', last_heartbeat_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(daemon_id)
    .execute(&pool)
    .await
    .expect("daemon transition");
    sqlx::query(
        "UPDATE company_trigger_subscriptions SET status='paused', last_fired_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(subscription_id)
    .execute(&pool)
    .await
    .expect("subscription transition");

    for (kind, aggregate_id, expected_status) in [
        ("automation_job", job_id, "running"),
        ("runtime_daemon", daemon_id, "idle"),
        ("trigger_subscription", subscription_id, "paused"),
    ] {
        let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
            "SELECT snapshot,aggregate_version,deleted FROM company_replay_scheduler($1,$2,$3)",
        )
        .bind(kind)
        .bind(company_id)
        .bind(aggregate_id)
        .fetch_one(&pool)
        .await
        .expect("scheduler replay");
        assert_eq!(replay.1, 2, "{kind} should have baseline + transition");
        assert!(!replay.2);
        assert_eq!(replay.0 .0["status"], expected_status);

        let drift: (bool, String) = sqlx::query_as(
            "SELECT has_drift,drift_kind FROM company_scheduler_projection_drift($1,$2,$3)",
        )
        .bind(kind)
        .bind(company_id)
        .bind(aggregate_id)
        .fetch_one(&pool)
        .await
        .expect("scheduler drift");
        assert!(!drift.0);
        assert_eq!(drift.1, "in_sync");

        let checkpoint: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,$2,$3,$4)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .bind(Uuid::new_v4())
                .fetch_one(&pool)
                .await
                .expect("scheduler checkpoint");
        assert_eq!(checkpoint.0["aggregate_version"], 2);
    }

    // Corrupt each hot projection without touching canonical history; admin
    // repair must restore it without appending synthetic events.
    sqlx::query("ALTER TABLE automation_jobs DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable job triggers");
    sqlx::query("UPDATE automation_jobs SET status='failed' WHERE id=$1")
        .bind(job_id)
        .execute(&pool)
        .await
        .expect("corrupt job cache");
    sqlx::query("ALTER TABLE automation_jobs ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("enable job triggers");

    sqlx::query("ALTER TABLE runtime_daemons DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable daemon triggers");
    sqlx::query("UPDATE runtime_daemons SET status='error' WHERE id=$1")
        .bind(daemon_id)
        .execute(&pool)
        .await
        .expect("corrupt daemon cache");
    sqlx::query("ALTER TABLE runtime_daemons ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("enable daemon triggers");

    sqlx::query("ALTER TABLE company_trigger_subscriptions DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable subscription triggers");
    sqlx::query("UPDATE company_trigger_subscriptions SET status='error' WHERE id=$1")
        .bind(subscription_id)
        .execute(&pool)
        .await
        .expect("corrupt subscription cache");
    sqlx::query("ALTER TABLE company_trigger_subscriptions ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("enable subscription triggers");

    for (kind, aggregate_id, expected_status) in [
        ("automation_job", job_id, "running"),
        ("runtime_daemon", daemon_id, "idle"),
        ("trigger_subscription", subscription_id, "paused"),
    ] {
        let request_id = Uuid::new_v4();
        let repaired: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_rebuild_projection($1,$2,$3,$4)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .bind(request_id)
                .fetch_one(&pool)
                .await
                .expect("scheduler repair");
        assert_eq!(repaired.0["aggregate_version"], 2);
        assert_eq!(repaired.0["idempotent"], false);

        let status: String = match kind {
            "automation_job" => {
                sqlx::query_scalar("SELECT status FROM automation_jobs WHERE id=$1")
                    .bind(aggregate_id)
                    .fetch_one(&pool)
                    .await
                    .expect("job status")
            }
            "runtime_daemon" => {
                sqlx::query_scalar("SELECT status FROM runtime_daemons WHERE id=$1")
                    .bind(aggregate_id)
                    .fetch_one(&pool)
                    .await
                    .expect("daemon status")
            }
            _ => sqlx::query_scalar("SELECT status FROM company_trigger_subscriptions WHERE id=$1")
                .bind(aggregate_id)
                .fetch_one(&pool)
                .await
                .expect("subscription status"),
        };
        assert_eq!(status, expected_status);
        let retry: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_rebuild_projection($1,$2,$3,$4)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .bind(request_id)
                .fetch_one(&pool)
                .await
                .expect("idempotent scheduler repair");
        assert_eq!(retry.0["idempotent"], true);
    }

    for (kind, aggregate_id) in [
        ("automation_job", job_id),
        ("runtime_daemon", daemon_id),
        ("trigger_subscription", subscription_id),
    ] {
        let exported: SqlxJson<Value> =
            sqlx::query_scalar("SELECT company_export_event_stream_head($1,$2,$3)")
                .bind(company_id)
                .bind(kind)
                .bind(aggregate_id)
                .fetch_one(&pool)
                .await
                .expect("scheduler event head");
        assert_eq!(exported.0["aggregate_version"], 2);
        assert_eq!(exported.0["event_count"], 2);
    }

    let mutation = sqlx::query(
        "UPDATE company_automation_job_events SET actor='forged' WHERE company_id=$1 AND job_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(job_id)
    .execute(&pool)
    .await
    .expect_err("scheduler history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let identity_mutation = sqlx::query("UPDATE automation_jobs SET kind='forged' WHERE id=$1")
        .bind(job_id)
        .execute(&pool)
        .await
        .expect_err("job semantic identity must be immutable");
    assert_eq!(database_code(&identity_mutation).as_deref(), Some("23514"));

    sqlx::query("DELETE FROM automation_jobs WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(job_id)
        .execute(&pool)
        .await
        .expect("job tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_automation_job($1,$2)",
    )
    .bind(company_id)
    .bind(job_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted job");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);
}
