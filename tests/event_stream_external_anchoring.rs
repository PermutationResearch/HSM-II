//! Contract tests for external anchoring of canonical immutable event streams.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'anchor task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed task")
}

#[sqlx::test(migrations = "./migrations")]
async fn every_registered_aggregate_has_an_external_head_dispatch(pool: PgPool) {
    let company_id = seed_company(&pool, "external-anchor-dispatch").await;
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind(company_id.to_string())
        .execute(&pool)
        .await
        .expect("set tenant context for authority head export");

    let registered: Vec<String> = sqlx::query_scalar(
        // The expected list is in byte order, whatever the server's collation.
        r#"SELECT DISTINCT aggregate_kind COLLATE "C" AS aggregate_kind
             FROM company_event_schema_registry
            ORDER BY 1"#,
    )
    .fetch_all(&pool)
    .await
    .expect("read registered aggregate kinds");
    let expected = vec![
        "active_model",
        "agent",
        "agent_channel_membership",
        "agent_squad",
        "agent_squad_member",
        "approval_request",
        "automation_job",
        "autonomy_policy",
        "company",
        "connector_account",
        "connector_oauth_state",
        "connector_session",
        "context_policy",
        "delegation",
        "dri_assignment",
        "external_record",
        "gateway_policy",
        "goal",
        "hitl_preference",
        "memory_edge",
        "memory_entry",
        "principal_token",
        "process_instance",
        "project",
        "review_annotation",
        "routine",
        "routine_run",
        "run",
        "run_fork",
        "run_fork_branch",
        "run_fork_branch_execution_intent",
        "run_wait_condition",
        "runtime_daemon",
        "shared_thread_session",
        "task_context",
        "task_metadata",
        "task_operational",
        "task_run_snapshot",
        "task_state",
        "tool_catalog",
        "tool_execution",
        "trigger_subscription",
        "workflow_frame",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    assert_eq!(registered, expected);

    // A random aggregate id deliberately has no history. Every registered
    // family should therefore reach its typed exporter and fail with the
    // documented no-data result; an unsupported/missing dispatch instead
    // surfaces as a check violation or privilege error. The company stream
    // is the one tenant-scoped exception: company creation seeds its baseline
    // under company_id, so export that real aggregate and require success.
    for aggregate_kind in expected {
        let aggregate_id = if aggregate_kind == "company" {
            company_id
        } else {
            Uuid::new_v4()
        };
        let result = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_export_event_stream_head($1,$2,$3)",
        )
        .bind(company_id)
        .bind(&aggregate_kind)
        .bind(aggregate_id)
        .fetch_one(&pool)
        .await;
        if aggregate_kind == "company" {
            let exported = result.expect("company baseline head export");
            assert_eq!(exported.0["aggregate_kind"], "company");
            assert_eq!(exported.0["aggregate_id"], company_id.to_string());
            continue;
        }
        let error = result.expect_err("an empty stream should fail only with no-data");
        let code = error
            .as_database_error()
            .and_then(|database| database.code())
            .map(|code| code.into_owned());
        assert_eq!(code.as_deref(), Some("P0002"), "{aggregate_kind}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn event_stream_export_anchor_and_verify_detects_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "external-anchor").await;
    let task_id = seed_task(&pool, company_id).await;
    sqlx::query("UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("append task-state event");

    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'task_state',$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("export event-stream head");
    assert_eq!(exported.0["schema"], "company_os.event_stream_head.v1");
    assert_eq!(exported.0["aggregate_kind"], "task_state");
    assert_eq!(exported.0["aggregate_version"], 2);
    assert_eq!(exported.0["event_count"], 2);
    assert!(exported.0["head_hash"]
        .as_str()
        .is_some_and(|hash| hash.len() == 64));

    let external_receipt = json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-anchor",
        "reference": "anchor/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "task_state",
        "aggregate_id": task_id.to_string(),
        "aggregate_version": exported.0["aggregate_version"],
        "event_count": exported.0["event_count"],
        "source_event_id": exported.0["source_event_id"],
        "head_hash": exported.0["head_hash"],
        "proof": {"signature": "independent-test-store-proof"}
    });
    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
             $1,'task_state',$2,$3,'test-anchor','anchor/0001',$4
         )",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(external_receipt))
    .fetch_one(&pool)
    .await
    .expect("record external event-stream anchor");
    assert_eq!(anchored.0["idempotent"], false);

    let anchor_id: Uuid = anchored.0["anchor_id"]
        .as_str()
        .expect("anchor id")
        .parse()
        .expect("anchor UUID");
    let verification: (bool, String) = sqlx::query_as(
        "SELECT valid,verification_kind
         FROM company_verify_event_stream_anchor($1)",
    )
    .bind(anchor_id)
    .fetch_one(&pool)
    .await
    .expect("verify external event-stream anchor");
    assert_eq!(verification, (true, "in_sync".to_string()));

    let retry: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
             $1,'task_state',$2,$3,'test-anchor','anchor/0001',$4
         )",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(
        anchored.0["request_id"]
            .as_str()
            .expect("request id")
            .parse::<Uuid>()
            .expect("request UUID"),
    )
    .bind(SqlxJson(json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-anchor",
        "reference": "anchor/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "task_state",
        "aggregate_id": task_id.to_string(),
        "aggregate_version": 2,
        "event_count": 2,
        "source_event_id": exported.0["source_event_id"],
        "head_hash": exported.0["head_hash"],
        "proof": {"signature": "independent-test-store-proof"}
    })))
    .fetch_one(&pool)
    .await
    .expect("retry external event-stream anchor");
    assert_eq!(retry.0["idempotent"], true);

    let mut corrupt_tx = pool.begin().await.expect("begin anchor drift corruption");
    sqlx::query("ALTER TABLE company_task_state_events DISABLE TRIGGER company_task_state_events_append_only")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable task-state append-only trigger");
    sqlx::query(
        "UPDATE company_task_state_events SET actor='owner-tampered'
         WHERE company_id=$1 AND task_id=$2 AND aggregate_version=2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("tamper event row for anchor verification");
    sqlx::query("ALTER TABLE company_task_state_events ENABLE TRIGGER company_task_state_events_append_only")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore task-state append-only trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit anchor drift corruption");

    let drifted: (bool, String) = sqlx::query_as(
        "SELECT valid,verification_kind
         FROM company_verify_event_stream_anchor($1)",
    )
    .bind(anchor_id)
    .fetch_one(&pool)
    .await
    .expect("verify drifted event-stream anchor");
    assert_eq!(drifted, (false, "stream_drift".to_string()));

    let mutation = sqlx::query(
        "UPDATE company_event_stream_anchors
         SET external_reference='rewritten' WHERE id=$1",
    )
    .bind(anchor_id)
    .execute(&pool)
    .await
    .expect_err("external anchors must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn event_stream_anchor_rejects_unbound_external_receipt(pool: PgPool) {
    let company_id = seed_company(&pool, "external-anchor-reject").await;
    let task_id = seed_task(&pool, company_id).await;
    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'task_state',$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("export event-stream head");

    let rejection = sqlx::query(
        "SELECT company_record_event_stream_anchor(
             $1,'task_state',$2,$3,'test-anchor','anchor/forged',$4
         )",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "wrong-namespace",
        "reference": "wrong-reference",
        "company_id": company_id.to_string(),
        "aggregate_kind": "task_state",
        "aggregate_id": task_id.to_string(),
        "aggregate_version": exported.0["aggregate_version"],
        "event_count": exported.0["event_count"],
        "source_event_id": exported.0["source_event_id"],
        "head_hash": "0000000000000000000000000000000000000000000000000000000000000000",
        "proof": {"signature": "not-bound"}
    })))
    .execute(&pool)
    .await
    .expect_err("unbound external receipt must be rejected");
    assert_eq!(
        rejection
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn event_stream_anchor_company_erasure_removes_local_anchor_rows(pool: PgPool) {
    let company_id = seed_company(&pool, "external-anchor-erasure").await;
    let task_id = seed_task(&pool, company_id).await;
    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'task_state',$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("export event-stream head");
    let request_id = Uuid::new_v4();
    sqlx::query(
        "SELECT company_record_event_stream_anchor(
             $1,'task_state',$2,$3,'test-anchor','anchor/erasure',$4
         )",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(request_id)
    .bind(SqlxJson(json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-anchor",
        "reference": "anchor/erasure",
        "company_id": company_id.to_string(),
        "aggregate_kind": "task_state",
        "aggregate_id": task_id.to_string(),
        "aggregate_version": 1,
        "event_count": 1,
        "source_event_id": exported.0["source_event_id"],
        "head_hash": exported.0["head_hash"],
        "proof": {"signature": "independent-test-store-proof"}
    })))
    .execute(&pool)
    .await
    .expect("record erasure anchor");

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company erasure must cascade local anchor rows");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_event_stream_anchors WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count erased local anchors");
    assert_eq!(remaining, 0);
}
