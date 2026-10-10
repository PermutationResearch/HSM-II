use super::*;
use serde_json::json;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn operating_context_rejects_unknown_fields_before_private_checkpoint(pool: sqlx::PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "registry-control-v2-test");

    let slug = format!("registry-control-v2-{}", uuid::Uuid::new_v4().simple());
    let company_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Registry control v2') RETURNING id",
    )
    .bind(slug)
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let task_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Bound context',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed task");
    let run_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed run");

    let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
    registry.register(Arc::new(
        crate::tools::company_os_tools::CompanyOperatingContextTool::new(),
    ));
    registry.set_private_tool_cycle_journal_scope(
        crate::company_os::tool_cycle_journal::ToolCycleJournalRunScope::new(
            pool.clone(),
            company_id,
            Some(task_id),
            run_id,
            "registry-control-v2-session",
        )
        .expect("valid journal scope"),
    );
    let call = ToolCall {
        name: "company_operating_context".into(),
        parameters: json!({
            "company_id":company_id,
            "task_id":task_id,
            "principal_token":"must-not-be-persisted",
        }),
        call_id: "control-v2-unknown-field".into(),
        harness_run: None,
        idempotency_key: None,
    };
    registry
        .bind_private_tool_cycle_call(&call.call_id, 1)
        .expect("bind private call");

    let result = registry.execute(call).await;
    assert!(!result.output.success);
    assert!(result
        .output
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("rejected before private checkpointing"));

    let key = crate::company_os::tool_cycle_resume::CycleKey {
        session_id: "registry-control-v2-session".into(),
        turn: 1,
    };
    let journal = crate::company_os::tool_cycle_journal::load(&pool, company_id, run_id, &key)
        .await
        .expect("load private journal");
    assert!(
        journal.is_empty(),
        "rejected fields reached durable storage"
    );
}
