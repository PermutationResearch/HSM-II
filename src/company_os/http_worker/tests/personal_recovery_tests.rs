use std::ffi::OsString;

use super::*;
#[sqlx::test(migrations = "./migrations")]
async fn native_reclaim_replays_private_provider_response_through_fresh_agent_loop(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-reclaim-agent-loop-test",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-reclaim-agent-loop-response").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        crate::company_os::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original native worker");

    // This is the state that survived the first process after the
    // provider gave an explicit terminal response but before it could
    // settle the worker. It deliberately contains no provider capability
    // that could authorize a second network request.
    let first_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        first.identity(),
        first.native_session_id().to_string(),
    )
    .expect("construct original private scope");
    let mut original_registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    original_registry.set_private_tool_cycle_journal_scope(first_scope);
    assert!(original_registry
        .checkpoint_private_provider_dispatch_intent(0)
        .await
        .expect("persist first-process provider intent"));
    let final_message = "Recovered final response without a second provider request.";
    original_registry
        .checkpoint_private_provider_accepted_response(
            0,
            &format!(
                r#"{{"tool":"finalize_response","parameters":{{"message":"{final_message}"}}}}"#
            ),
        )
        .await
        .expect("persist first-process accepted provider response");
    drop(original_registry);

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire crashed worker lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        crate::company_os::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim exact native run");
    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first.identity().run_id);
    assert_eq!(reclaimed.native_session_id(), first.native_session_id());

    // Fresh construction models the replacement worker process: it has no
    // in-memory conversation or provider state, only the authenticated
    // reclaimed run/session journal.
    let home = tempfile::tempdir().expect("fresh agent home");
    let mut recovered_agent = PrivateRecoveryTestAgent::initialize_fresh(home.path())
        .await
        .expect("construct replacement agent");
    recovered_agent
        .tool_registry
        .set_private_tool_cycle_journal_scope(
            native_worker_private_tool_cycle_scope(
                pool.clone(),
                company_id,
                task_id,
                reclaimed.identity(),
                reclaimed.native_session_id().to_string(),
            )
            .expect("construct reclaimed private scope"),
        );
    let usage_before = recovered_agent.llm.usage_snapshot();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        recovered_agent.handle_message(Message {
            id: format!("reclaimed-worker-{task_id}"),
            platform: Platform::Web,
            channel_id: "company-os".to_string(),
            channel_name: Some("company-os".to_string()),
            user_id: "worker-test".to_string(),
            user_name: "worker-test".to_string(),
            content: "/agent ## Your execution identity\ncontinue recovered task".to_string(),
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        }),
    )
    .await
    .expect("replayed provider response must not wait on a provider")
    .expect("fresh agent loop completes from private replay");
    assert!(reply.starts_with(final_message));
    assert_eq!(
        recovered_agent.llm.usage_snapshot(),
        usage_before,
        "the fresh process must consume the encrypted response without llm.chat"
    );

    let public_records: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3",
    )
    .bind(company_id)
    .bind(reclaimed.identity().run_id)
    .bind(reclaimed.native_session_id())
    .fetch_one(&pool)
    .await
    .expect("load public replay records");
    let public_text = public_records.to_string();
    assert!(public_text.contains("provider_resume_receipt"));
    assert!(!public_text.contains(final_message));
    assert!(!public_text.contains("native-provider-key"));

    std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
    std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
}

struct RestoredEnvVar {
    key: &'static str,
    previous: Option<OsString>,
}

impl RestoredEnvVar {
    fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }
}

impl Drop for RestoredEnvVar {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn recovered_last_turn_tool_skips_unjournaled_finalize_fallback(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
    let _max_turns = RestoredEnvVar::set("HSM_HERMES_MAX_TURNS", "1");
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-reclaim-last-turn-tool-test",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-reclaim-last-turn-tool").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        crate::company_os::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original native worker");
    let first_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        first.identity(),
        first.native_session_id().to_string(),
    )
    .expect("construct original private scope");
    let mut original_registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    original_registry.set_private_tool_cycle_journal_scope(first_scope);
    assert!(original_registry
        .checkpoint_private_provider_dispatch_intent(0)
        .await
        .expect("persist first-process provider intent"));
    original_registry
        .checkpoint_private_provider_accepted_response(
            0,
            r#"{"tool":"system_info","parameters":{}}"#,
        )
        .await
        .expect("persist accepted non-finalizing tool response");
    drop(original_registry);

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire crashed worker lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        crate::company_os::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim exact native run");
    assert!(reclaimed.reclaimed());

    let home = tempfile::tempdir().expect("fresh agent home");
    let mut recovered_agent = PrivateRecoveryTestAgent::initialize_fresh(home.path())
        .await
        .expect("construct replacement agent");
    recovered_agent
        .tool_registry
        .set_private_tool_cycle_journal_scope(
            native_worker_private_tool_cycle_scope(
                pool.clone(),
                company_id,
                task_id,
                reclaimed.identity(),
                reclaimed.native_session_id().to_string(),
            )
            .expect("construct reclaimed private scope"),
        );
    let usage_before = recovered_agent.llm.usage_snapshot();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        recovered_agent.handle_message(Message {
            id: format!("reclaimed-last-turn-worker-{task_id}"),
            platform: Platform::Web,
            channel_id: "company-os".to_string(),
            channel_name: Some("company-os".to_string()),
            user_id: "worker-test".to_string(),
            user_name: "worker-test".to_string(),
            content: "/agent ## Your execution identity\ncontinue recovered task".to_string(),
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        }),
    )
    .await
    .expect("last-turn replay must not wait on a provider")
    .expect("fresh agent loop completes after replayed tool");
    assert!(reply.contains("max-turn recovery synthesized a typed artifact"));
    assert_eq!(
        recovered_agent.llm.usage_snapshot(),
        usage_before,
        "private recovery must not call the unjournaled post-loop llm.chat fallback"
    );

    std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
    std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
}
