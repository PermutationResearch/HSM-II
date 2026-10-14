use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn historical_worker_dispatch_rows_are_receipted_and_never_gain_authority(
    pool: sqlx::PgPool,
) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-history-a','Worker history A') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-history-b','Worker history B') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'done task','done',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'open task','in_progress',1) RETURNING id",
    )
    .bind(other_company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
           VALUES($1,$2,'hsm','running','{"task_lifecycle_authority":"canonical"}'::jsonb)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();

    // Reproduce pre-classification rows in an isolated test database. The
    // migration trigger is disabled only for fixture construction.
    sqlx::query(
        "ALTER TABLE agent_runs_stored DISABLE TRIGGER agent_runs_single_canonical_running_task",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE agent_runs_stored DISABLE TRIGGER agent_runs_enforce_worker_dispatch_observational",
    )
    .execute(&pool)
    .await
    .unwrap();
    let stale_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,external_system,status,started_at,meta
           ) VALUES(
               $1,$2,'worker-dispatch-chat','running',now()-interval '8 days',
               '{"execution_mode":"worker","triggered_by":"worker-dispatch-chat"}'::jsonb
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let terminal_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,external_system,status,started_at,finished_at,meta
           ) VALUES(
               $1,$2,'worker-dispatch','success',now()-interval '8 days',now()-interval '7 days',
               '{"execution_mode":"worker","triggered_by":"worker-dispatch"}'::jsonb
           ) RETURNING id"#,
    )
    .bind(other_company_id)
    .bind(other_task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE agent_runs_stored ENABLE TRIGGER agent_runs_single_canonical_running_task",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE agent_runs_stored ENABLE TRIGGER agent_runs_enforce_worker_dispatch_observational",
    )
    .execute(&pool)
    .await
    .unwrap();

    let counts: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_worker_dispatch_lifecycle_authority()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(counts, (2, 1));

    let stale: (String, Option<String>, SqlxJson<Value>) =
        sqlx::query_as("SELECT status,finished_at::text,meta FROM agent_runs WHERE id=$1")
            .bind(stale_run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stale.0, "cancelled");
    assert!(stale.1.is_some());
    assert_eq!(stale.2 .0["task_lifecycle_authority"], "none");
    assert_eq!(
        stale.2 .0["result_classification"],
        "observational_nonterminal"
    );
    assert_eq!(stale.2 .0["historical_original_status"], "running");
    assert_eq!(stale.2 .0["outcome_inferred"], false);

    let terminal: (String, SqlxJson<Value>) =
        sqlx::query_as("SELECT status,meta FROM agent_runs WHERE id=$1")
            .bind(terminal_run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(terminal.0, "success");
    assert_eq!(terminal.1 .0["task_lifecycle_authority"], "none");

    let receipt: (String, bool, bool, SqlxJson<Value>) = sqlx::query_as(
        r#"SELECT reconciliation_action,canonical_lane_overlap,outcome_inferred,evidence
           FROM company_agent_run_lifecycle_classification_receipts
           WHERE run_id=$1"#,
    )
    .bind(stale_run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        receipt.0,
        "cancelled_stale_observational_without_outcome_inference"
    );
    assert!(receipt.1);
    assert!(!receipt.2);
    assert_eq!(
        receipt.3 .0["writer_contract"],
        "console_generic_agent_runs_api"
    );

    let report: (i64, i64) = sqlx::query_as(
        r#"SELECT COALESCE(sum(unclassified_rows),0)::bigint,
                  COALESCE(sum(running_rows),0)::bigint
           FROM company_worker_dispatch_lifecycle_authority_report"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(report, (0, 0));

    let mut readonly = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_readonly")
        .execute(&mut *readonly)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *readonly)
        .await
        .unwrap();
    let visible_receipt_companies: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT company_id FROM company_agent_run_lifecycle_classification_receipts ORDER BY company_id",
    )
    .fetch_all(&mut *readonly)
    .await
    .unwrap();
    assert_eq!(visible_receipt_companies, vec![company_id]);
    let visible_report_companies: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT company_id FROM company_worker_dispatch_lifecycle_authority_report ORDER BY company_id",
    )
    .fetch_all(&mut *readonly)
    .await
    .unwrap();
    assert_eq!(visible_report_companies, vec![company_id]);
    readonly.rollback().await.unwrap();

    let privileges: (bool, bool, bool) = sqlx::query_as(
        r#"SELECT
               has_function_privilege(
                   'hsm_admin',
                   'company_reconcile_worker_dispatch_lifecycle_authority()',
                   'EXECUTE'
               ),
               has_function_privilege(
                   'hsm_company_runtime',
                   'company_reconcile_worker_dispatch_lifecycle_authority()',
                   'EXECUTE'
               ),
               has_table_privilege(
                   'hsm_company_readonly',
                   'company_agent_run_lifecycle_classification_receipts',
                   'SELECT'
               )"#,
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(privileges, (true, false, true));

    let replay: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_worker_dispatch_lifecycle_authority()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(replay, (0, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn delayed_retry_appends_truthful_stale_cancellation_receipt(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-delayed-retry','Worker delayed retry') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'task','in_progress',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,external_system,status,started_at,meta
           ) VALUES(
               $1,$2,'worker-dispatch','running',now()-interval '23 hours',
               '{"task_lifecycle_authority":"none","result_classification":"observational_nonterminal"}'::jsonb
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let first: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_worker_dispatch_lifecycle_authority()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(first, (1, 0));

    let first_action: String = sqlx::query_scalar(
        "SELECT reconciliation_action FROM company_agent_run_lifecycle_classification_receipts WHERE run_id=$1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(first_action, "classified_observational");

    sqlx::query("UPDATE agent_runs SET started_at=now()-interval '25 hours' WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

    let delayed: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_worker_dispatch_lifecycle_authority()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(delayed, (0, 1));

    let run: (String, Option<String>) =
        sqlx::query_as("SELECT status,finished_at::text FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(run.0, "cancelled");
    assert!(run.1.is_some());

    let actions: Vec<String> = sqlx::query_scalar(
        r#"SELECT reconciliation_action
           FROM company_agent_run_lifecycle_classification_receipts
           WHERE run_id=$1
           ORDER BY created_at,id"#,
    )
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        actions,
        vec![
            "classified_observational".to_owned(),
            "cancelled_stale_observational_without_outcome_inference".to_owned(),
        ]
    );

    let replay: (i64, i64) =
        sqlx::query_as("SELECT * FROM company_reconcile_worker_dispatch_lifecycle_authority()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(replay, (0, 1));
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agent_run_lifecycle_classification_receipts WHERE run_id=$1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipt_count, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn worker_dispatch_writer_must_be_explicitly_observational(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-writer-boundary','Worker writer boundary') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let rejected = sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
           VALUES($1,$2,'worker-dispatch','success','{}'::jsonb)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("unclassified writer must fail closed");
    assert_eq!(
        rejected
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514")
    );

    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
           VALUES(
               $1,$2,'worker-dispatch','running',
               '{"task_lifecycle_authority":"none","result_classification":"observational_nonterminal"}'::jsonb
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();

    let canonical_capacity_count: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM agent_runs
           WHERE company_id=$1 AND task_id=$2 AND status='running'
             AND COALESCE(meta->>'task_lifecycle_authority','canonical')<>'none'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(canonical_capacity_count, 0);
}
