use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_trace_and_no_evidence_receive_distinct_receipted_dispositions(pool: sqlx::PgPool) {
    let company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('canonical-history','Canonical history') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    let task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'done','done',1) RETURNING id",
    ).bind(company).fetch_one(&pool).await.unwrap();

    sqlx::query("DROP INDEX uq_agent_runs_one_canonical_running_per_task")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "ALTER TABLE agent_runs_stored DISABLE TRIGGER agent_runs_single_canonical_running_task",
    )
    .execute(&pool)
    .await
    .unwrap();
    let traced: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at) VALUES($1,$2,'hsm','running',now()-interval '8 days') RETURNING id",
    ).bind(company).bind(task).fetch_one(&pool).await.unwrap();
    let unknown: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at) VALUES($1,$2,'hsm','running',now()-interval '7 days') RETURNING id",
    ).bind(company).bind(task).fetch_one(&pool).await.unwrap();
    sqlx::query(
        "ALTER TABLE agent_runs_stored ENABLE TRIGGER agent_runs_single_canonical_running_task",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_run_traces(company_id,run_id,task_id,actor,prompt_hash,outcome) VALUES($1,$2,$3,'worker','exact-success','success')",
    ).bind(company).bind(traced).bind(task).execute(&pool).await.unwrap();

    let result: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_stale_canonical_running_agent_runs()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(result, (2, 0));

    let rows: Vec<(Uuid,String,SqlxJson<Value>)> = sqlx::query_as(
        "SELECT run_id,disposition,evidence FROM company_agent_run_terminal_reconciliation_receipts ORDER BY run_id",
    ).fetch_all(&pool).await.unwrap();
    assert_eq!(rows.len(), 2);
    let traced_receipt = rows.iter().find(|row| row.0 == traced).unwrap();
    let unknown_receipt = rows.iter().find(|row| row.0 == unknown).unwrap();
    assert_eq!(traced_receipt.1, "success");
    assert_eq!(traced_receipt.2 .0["outcome_inferred"], false);
    assert_eq!(unknown_receipt.1, "cancelled");
    assert_eq!(unknown_receipt.2 .0["trace_count"], 0);

    sqlx::query(
        "CREATE UNIQUE INDEX uq_agent_runs_one_canonical_running_per_task ON agent_runs_stored(company_id,task_id) WHERE status='running' AND task_id IS NOT NULL AND external_system IN ('hsm','hsm_auto','external_adapter') AND COALESCE(meta->>'task_lifecycle_authority','canonical')<>'none'",
    ).execute(&pool).await.unwrap();
    let replay: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_stale_canonical_running_agent_runs()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(replay, (0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn conflicting_trace_evidence_fails_closed(pool: sqlx::PgPool) {
    let company: Uuid=sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('canonical-conflict','Canonical conflict') RETURNING id",
    ).fetch_one(&pool).await.unwrap();
    let task: Uuid=sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'done','done',1) RETURNING id",
    ).bind(company).fetch_one(&pool).await.unwrap();
    let run: Uuid=sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at) VALUES($1,$2,'hsm','running',now()-interval '8 days') RETURNING id",
    ).bind(company).bind(task).fetch_one(&pool).await.unwrap();
    for outcome in ["success", "error"] {
        sqlx::query("INSERT INTO agent_run_traces(company_id,run_id,task_id,actor,prompt_hash,outcome) VALUES($1,$2,$3,'worker',$4,$5)")
            .bind(company).bind(run).bind(task).bind(outcome).bind(outcome).execute(&pool).await.unwrap();
    }
    let result: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_stale_canonical_running_agent_runs()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(result, (0, 0));
    let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(run)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "running");
}
