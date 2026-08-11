//! `company_tool_executions` is a mutable provider-facing projection, never
//! the source of truth.  Every lifecycle transition must be replayable without
//! copying the encrypted operand escrow into the public event ledger.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn tool_execution_history_replays_repairs_and_exports_without_ciphertext(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("tool-execution-events-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let execution_id = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO company_tool_executions(
             id,company_id,tool_key,status,args,flow,resume_token,
             resume_claim_generation,encrypted_args,idempotency_key
         ) VALUES($1,$2,'demo.invoke','paused_auth',$3,$4,'hash:resume',0,
                   'ciphertext:must-not-be-copied','idem-1')",
    )
    .bind(execution_id)
    .bind(company_id)
    .bind(SqlxJson(serde_json::json!({"value":"[redacted]"})))
    .bind(SqlxJson(serde_json::json!({"source":"test"})))
    .execute(&pool)
    .await
    .expect("baseline execution");

    sqlx::query(
        "UPDATE company_tool_executions
            SET status='running', resume_claimed_by='operator',
                resume_lease_expires_at=clock_timestamp()+interval '5 minutes',
                updated_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(execution_id)
    .execute(&pool)
    .await
    .expect("running transition");
    sqlx::query(
        "UPDATE company_tool_executions
            SET status='success', result=$3, error=NULL, resume_token=NULL,
                resume_claimed_by=NULL, resume_lease_expires_at=NULL,
                encrypted_args=NULL, updated_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(execution_id)
    .bind(SqlxJson(
        serde_json::json!({"ok":true,"secret":"[redacted]"}),
    ))
    .execute(&pool)
    .await
    .expect("terminal transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_tool_execution($1,$2)",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("replay execution");
    assert_eq!(replay.1, 3);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["status"], "success");
    assert!(replay.0 .0["encrypted_args_sha256"].is_null());

    let baseline: (SqlxJson<Value>,) = sqlx::query_as(
        "SELECT snapshot FROM company_tool_execution_events
          WHERE company_id=$1 AND execution_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("baseline event");
    assert!(!baseline.0 .0.get("encrypted_args").is_some());
    assert_eq!(
        baseline.0 .0["encrypted_args_sha256"],
        "bd4b5ca8f389625a8918cb2e21400af151630b76419c6c1edf92c17c69cbc662"
    );

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_tool_execution_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("execution drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'tool_execution',$2,$3)")
            .bind(company_id)
            .bind(execution_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("execution checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 3);

    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query(
        "ALTER TABLE company_tool_executions DISABLE TRIGGER company_tool_executions_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("disable execution trigger");
    sqlx::query(
        "UPDATE company_tool_executions SET status='error',error='corrupt-cache'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(execution_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt execution projection");
    sqlx::query(
        "ALTER TABLE company_tool_executions ENABLE TRIGGER company_tool_executions_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("restore execution trigger");
    corrupt_tx.commit().await.expect("commit corruption");

    let corrupted: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_tool_execution_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("corrupted execution drift");
    assert!(corrupted.0);
    assert_eq!(corrupted.1, "snapshot_mismatch");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'tool_execution',$2,$3)")
            .bind(company_id)
            .bind(execution_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair execution projection");
    assert_eq!(repaired.0["aggregate_version"], 3);
    assert_eq!(repaired.0["idempotent"], false);

    let repaired_status: String = sqlx::query_scalar(
        "SELECT status FROM company_tool_executions WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("repaired execution");
    assert_eq!(repaired_status, "success");

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_tool_execution_events
          WHERE company_id=$1 AND execution_id=$2",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("event count");
    assert_eq!(event_count, 3, "repair must not append a synthetic event");

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'tool_execution',$2,$3)")
            .bind(company_id)
            .bind(execution_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("second repair request");
    assert_eq!(retry.0["idempotent"], true);

    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'tool_execution',$2)")
            .bind(company_id)
            .bind(execution_id)
            .fetch_one(&pool)
            .await
            .expect("export execution head");
    assert_eq!(exported.0["aggregate_version"], 3);
    assert_eq!(exported.0["event_count"], 3);

    let mutation = sqlx::query(
        "UPDATE company_tool_execution_events SET actor='forged'
          WHERE company_id=$1 AND execution_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(execution_id)
    .execute(&pool)
    .await
    .expect_err("execution history must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    let identity_mutation = sqlx::query(
        "UPDATE company_tool_executions SET tool_key='other.invoke'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(execution_id)
    .execute(&pool)
    .await
    .expect_err("execution identity must be immutable");
    assert_eq!(
        identity_mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("DELETE FROM company_tool_executions WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(execution_id)
        .execute(&pool)
        .await
        .expect("append execution tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_tool_execution($1,$2)",
    )
    .bind(company_id)
    .bind(execution_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted execution");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 4);
    assert!(deleted.2);

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("tenant erasure");
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_tool_execution_events WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("execution event erasure");
    assert_eq!(remaining, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn tool_execution_idempotency_remains_tenant_scoped(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("tool-execution-idempotency-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    for tool_key in ["first.invoke", "second.invoke"] {
        sqlx::query(
            "INSERT INTO company_tool_executions(
                 company_id,tool_key,status,args,flow,idempotency_key
             ) VALUES($1,$2,'success','{}','{}','same-request')",
        )
        .bind(company_id)
        .bind(tool_key)
        .execute(&pool)
        .await
        .expect("different tool keys may reuse a request key");
    }
    let duplicate = sqlx::query(
        "INSERT INTO company_tool_executions(
             company_id,tool_key,status,args,flow,idempotency_key
         ) VALUES($1,'first.invoke','success','{}','{}','same-request')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("same tool idempotency key must remain unique");
    assert_eq!(
        duplicate
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23505")
    );
}
