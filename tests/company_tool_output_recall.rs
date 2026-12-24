//! Public registry seam for the opt-in Company's original-output recall tool.

use hsm_agent_tools::{Tool, ToolContext, ToolInput};
use hsm_agent_transport::{spill_tool_result, MemorySpillStore, RecallStore};
use hyper_stigmergy::{
    company_os::agent_transport_adapter::{install_tool_output_recall, CompanyOsSpillStore},
    tools::{agent_tools_facade::RegistryBackedToolFacade, ToolPermissionContext, ToolRegistry},
};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

async fn recall_fixture(
    permissions: ToolPermissionContext,
    bound_session: &str,
) -> (RegistryBackedToolFacade, Value, String) {
    let store = Arc::new(MemorySpillStore::default());
    let original = "exact original αβγ\n".repeat(100);
    let spilled = spill_tool_result(store.clone(), "admitted-session", 1, "read", &original, 32)
        .await
        .expect("persist fixture before exposing locator");
    let arguments = json!({
        "locator": spilled.locator,
        "expected_digest": spilled.content_digest,
        "offset_bytes": 0,
        "max_bytes": 64,
    });
    let mut registry = ToolRegistry::new_with_permissions(permissions);
    install_tool_output_recall(&mut registry, store, bound_session);
    let facade = RegistryBackedToolFacade::from_registry(
        Arc::new(tokio::sync::Mutex::new(registry)),
        "recall_tool_output",
    )
    .await
    .expect("registered recall descriptor");
    (facade, arguments, original)
}

async fn execute(
    facade: &RegistryBackedToolFacade,
    arguments: &Value,
) -> hsm_agent_tools::ToolExecution {
    let call_id = format!("recall-test-{}", Uuid::new_v4());
    facade
        .execute(
            ToolInput::function(arguments).unwrap(),
            ToolContext {
                // The legacy wrapper uses its host-bound admitted session.
                session_id: "untrusted-other-session",
                call_id: &call_id,
            },
        )
        .await
}

#[tokio::test]
async fn model_visible_recall_returns_exact_page_through_registry() {
    let (facade, arguments, original) =
        recall_fixture(ToolPermissionContext::permissive(), "admitted-session").await;
    let result = execute(&facade, &arguments).await;
    assert!(
        result.success(),
        "registry recall failed: {}",
        result.output
    );
    let page: Value = serde_json::from_str(&result.output).expect("bounded page JSON");
    let content = page["content"].as_str().expect("exact content field");
    assert!(!content.is_empty(), "recall must recover omitted evidence");
    assert!(
        original.starts_with(content),
        "page must quote original bytes"
    );
    assert!(content.len() <= 64, "page must honor the requested bound");
    assert_eq!(page["eof"], false);
    assert!(page["next_offset_bytes"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn model_visible_recall_rejects_changed_digest_and_wrong_session() {
    let (facade, mut arguments, _) =
        recall_fixture(ToolPermissionContext::permissive(), "admitted-session").await;
    arguments["expected_digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    assert!(!execute(&facade, &arguments).await.success());

    let (facade, arguments, _) =
        recall_fixture(ToolPermissionContext::permissive(), "another-session").await;
    assert!(!execute(&facade, &arguments).await.success());
}

#[tokio::test]
async fn model_visible_recall_respects_registry_firewall() {
    let (facade, arguments, _) = recall_fixture(
        ToolPermissionContext::with_blocked_prefixes(["recall_"]),
        "admitted-session",
    )
    .await;
    let result = execute(&facade, &arguments).await;
    assert!(!result.success(), "recall cannot bypass registry policy");
    assert!(result.output.contains("blocked"), "{}", result.output);
}

#[tokio::test]
async fn company_store_requires_admitted_recall_session_before_database_access() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    let store = CompanyOsSpillStore::new(
        pool,
        Uuid::new_v4(),
        Uuid::new_v4(),
        None,
        None,
        "test-actor",
        json!({}),
    )
    .unwrap();
    let error = RecallStore::get(&store, "hsm-spill://admitted-session/1/read")
        .await
        .expect_err("unbound recall must fail closed without touching database");
    assert!(error.contains("requires an admitted session"), "{error}");
}

/// This test never migrates or deletes database rows itself. The caller must
/// provision and later drop its uniquely named, fully migrated scratch database.
/// Objects are deleted by their indexed keys even when an assertion fails.
#[cfg(feature = "s3-object-storage")]
mod live {
    use super::*;
    use anyhow::{anyhow, ensure, Context};
    use futures::FutureExt;
    use hsm_agent_transport::{
        tower::Service, ChatMessage, ChatResponse, ChatRole, DeterministicEvidenceReducer,
        DurableTurnCursor, EvidenceReducer, ObservationProjectionPolicy, ProviderAttempt,
        ProviderToolCall, ProviderTurnExecutor, RecoveryCapability, SpillStore,
        TaskAwareEvidenceReducer, ToolAdmission, ToolExecutionJournal, TraceContext,
        TransportError,
    };
    use sqlx::PgPool;
    use std::{
        panic::AssertUnwindSafe,
        sync::Mutex,
        task::{Context as TaskContext, Poll},
    };

    struct FixtureSourceRead(String);

    // Production journal scope is authority-owned. Only this external sink
    // is substituted; the registry, spill index/receipt and S3 remain real.
    struct RecordingToolJournal(tokio::sync::mpsc::UnboundedSender<ToolExecution>);

    #[async_trait::async_trait]
    impl ToolExecutionJournal for RecordingToolJournal {
        async fn admit(
            &self,
            _: &str,
            _: u64,
            _: &ProviderToolCall,
            _: &TraceContext,
        ) -> Result<ToolAdmission, String> {
            Ok(ToolAdmission::Execute)
        }

        async fn complete(
            &self,
            _: &str,
            _: u64,
            _: &ProviderToolCall,
            result: &ToolExecution,
            _: &TraceContext,
        ) -> Result<(), String> {
            self.0
                .send(result.clone())
                .map_err(|_| "fixture completion sink was closed".into())
        }
    }

    #[async_trait::async_trait]
    impl hyper_stigmergy::tools::Tool for FixtureSourceRead {
        fn name(&self) -> &str {
            "read"
        }
        fn description(&self) -> &str {
            "Read the immutable source fixture."
        }
        fn parameters_schema(&self) -> Value {
            json!({"type":"object"})
        }
        async fn execute(&self, _: Value) -> hyper_stigmergy::tools::ToolOutput {
            hyper_stigmergy::tools::ToolOutput::success(self.0.clone())
        }
    }

    #[derive(Clone, Default)]
    struct ProjectionProvider(Arc<Mutex<Vec<Vec<ChatMessage>>>>);

    impl Service<ProviderAttempt> for ProjectionProvider {
        type Response = ChatResponse;
        type Error = TransportError;
        type Future = std::future::Ready<Result<ChatResponse, TransportError>>;

        fn poll_ready(&mut self, _: &mut TaskContext<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn call(&mut self, attempt: ProviderAttempt) -> Self::Future {
            let mut seen = self.0.lock().unwrap();
            let calls = match seen.len() {
                0 => vec![ProviderToolCall {
                    id: "pipeline-read".into(),
                    name: "read".into(),
                    arguments: json!({"path":"fixture.rs"}).to_string(),
                }],
                1 => {
                    let receipt: Value = attempt
                        .messages
                        .iter()
                        .find(|message| message.tool_call_id.as_deref() == Some("pipeline-read"))
                        .and_then(|message| serde_json::from_str(&message.content).ok())
                        .unwrap_or(Value::Null);
                    vec![ProviderToolCall { id:"pipeline-recall".into(), name:"recall_tool_output".into(), arguments:json!({
                        "locator":receipt["locator"], "expected_digest":receipt["source_digest"], "offset_bytes":0, "max_bytes":4096
                    }).to_string() }]
                }
                _ => Vec::new(),
            };
            seen.push(attempt.messages);
            std::future::ready(Ok(ChatResponse {
                message: if calls.is_empty() {
                    "Recovered original evidence".into()
                } else {
                    String::new()
                },
                tool_calls: calls,
                total_tokens: None,
                provider_usage: None,
                time_to_first_token_ms: None,
                reasoning: Vec::new(),
                usage: Default::default(),
                output_truncated: false,
            }))
        }
    }

    async fn verified_pipeline(
        pool: &PgPool,
        company: Uuid,
        run: Uuid,
        session: &str,
        original: &str,
    ) -> anyhow::Result<()> {
        let workspace = tempfile::tempdir().context("isolated source fixture workspace")?;
        tokio::fs::write(workspace.path().join("fixture.rs"), original).await?;
        let spill = Arc::new(store(pool, company, run, session));
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        registry.register(Arc::new(FixtureSourceRead(original.to_owned())));
        install_tool_output_recall(&mut registry, spill.clone(), session);
        let registry = Arc::new(tokio::sync::Mutex::new(registry));
        let read = RegistryBackedToolFacade::from_registry(registry.clone(), "read")
            .await
            .map_err(anyhow::Error::msg)?
            .with_workspace_root(workspace.path().to_path_buf());
        let recall = RegistryBackedToolFacade::from_registry(registry, "recall_tool_output")
            .await
            .map_err(anyhow::Error::msg)?
            .with_workspace_root(workspace.path().to_path_buf());
        let tools = hsm_agent_tools::Tools::builder()
            .without_defaults()
            .tool(read)
            .tool(recall)
            .build()?;
        let (journal, mut completions) = tokio::sync::mpsc::unbounded_channel();
        let provider = ProjectionProvider::default();
        let reducer: Arc<dyn EvidenceReducer> =
            if hsm_agent_transport::task_aware_compression_enabled() {
                Arc::new(TaskAwareEvidenceReducer)
            } else {
                Arc::new(DeterministicEvidenceReducer)
            };
        let executor = ProviderTurnExecutor::new(
            provider.clone(),
            RecoveryCapability::ReconcileOnly,
            DurableTurnCursor::fresh(),
        )
        .tools(tools)
        .deferred_tool_discovery(false)
        .tool_journal(Arc::new(RecordingToolJournal(journal)))
        .spill_store(spill.clone(), 2048)
        .observation_projection_policy(ObservationProjectionPolicy::VerifiedEvidenceReceipt {
            max_quote_lines: 8,
        })
        .evidence_reducer(reducer)
        .compression_goal("Find deadline calculation");
        let mut runtime = hsm_agent_runtime::RuntimeSession::new(
            hsm_agent_runtime::RuntimeSurface::Console,
            session,
            executor,
        )?;
        let terminal = runtime
            .run_turn("Find deadline calculation", |_| Ok(()))
            .await?;
        ensure!(
            terminal.is_success(),
            "live projection/recall turn failed: {terminal:?}"
        );
        let seen = provider.0.lock().unwrap().clone();
        ensure!(
            seen.len() == 3,
            "provider must observe compressed read then original recall"
        );
        let compact = seen[1]
            .iter()
            .find(|message| {
                message.role == ChatRole::Tool
                    && message.tool_call_id.as_deref() == Some("pipeline-read")
            })
            .context("model-visible compressed source result")?;
        let receipt: Value =
            serde_json::from_str(&compact.content).context("verified receipt JSON")?;
        ensure!(
            receipt["schema"] == "hsm.evidence_receipt.v1",
            "source result fell back instead of yielding verified evidence"
        );
        ensure!(
            compact.content.len() < 2048
                && compact
                    .content
                    .contains("let deadline = clock.now() + timeout;"),
            "current goal's source evidence must survive bounded compression"
        );
        ensure!(
            receipt["reducer"] == "task_aware_exact_line_v1",
            "live pipeline did not use the task-aware selector"
        );
        for quote in receipt["exact_quotes"]
            .as_array()
            .context("exact receipt quotes")?
        {
            ensure!(
                original.lines().any(|line| Some(line) == quote.as_str()),
                "receipt invented a source line"
            );
        }
        let locator = receipt["locator"]
            .as_str()
            .context("source recall locator")?;
        ensure!(
            RecallStore::get(&*spill, locator)
                .await
                .map_err(anyhow::Error::msg)?
                .as_deref()
                == Some(original),
            "compressed observation's original was not persisted in real storage"
        );
        let recalled = seen[2]
            .iter()
            .find(|message| {
                message.role == ChatRole::Tool
                    && message.tool_call_id.as_deref() == Some("pipeline-recall")
            })
            .context("model-visible original recall")?;
        let page: Value = serde_json::from_str(&recalled.content)?;
        let content = page["content"].as_str().context("original recall page")?;
        ensure!(
            !content.is_empty() && original.starts_with(content),
            "provider did not receive an exact original page"
        );
        let full_execution = completions
            .try_recv()
            .context("source completion at the external journal seam")?;
        ensure!(
            full_execution.success() && full_execution.output == original,
            "execution journal must receive full original evidence before provider compression"
        );
        let recall_execution = completions
            .try_recv()
            .context("recall completion at the external journal seam")?;
        ensure!(
            recall_execution.success() && recall_execution.output == recalled.content,
            "provider recall page must match its authoritative execution result"
        );
        Ok(())
    }

    fn store(pool: &PgPool, company: Uuid, run: Uuid, session: &str) -> CompanyOsSpillStore {
        CompanyOsSpillStore::new(
            pool.clone(),
            company,
            run,
            None,
            None,
            "compression-live-fixture",
            json!({"source":"company_tool_output_recall_live_test"}),
        )
        .expect("fixed fixture governance is valid")
        .with_recall_session(session)
    }

    async fn facade(
        store: CompanyOsSpillStore,
        session: &str,
    ) -> anyhow::Result<RegistryBackedToolFacade> {
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        install_tool_output_recall(&mut registry, Arc::new(store), session);
        RegistryBackedToolFacade::from_registry(
            Arc::new(tokio::sync::Mutex::new(registry)),
            "recall_tool_output",
        )
        .await
        .map_err(anyhow::Error::msg)
    }

    async fn exercise(
        pool: &PgPool,
        fixture_pool: &PgPool,
        company: Uuid,
        other_company: Uuid,
        run: Uuid,
        other_run: Uuid,
        session: &str,
    ) -> anyhow::Result<()> {
        for id in [company, other_company] {
            sqlx::query("INSERT INTO companies(id,slug,display_name,metadata) VALUES($1,$2,'Tool compression isolated live fixture',$3)")
                .bind(id)
                .bind(format!("compression-live-{id}"))
                .bind(json!({"fixture":"task_aware_tool_compression_live"}))
                .execute(fixture_pool).await.context("seed isolated fixture company")?;
        }
        for (id, owner) in [
            (run, company),
            (other_run, company),
            (Uuid::new_v4(), other_company),
        ] {
            let mut tx = company_os_core::database::begin_tenant_transaction(pool, owner).await?;
            sqlx::query(
                "INSERT INTO agent_runs(id,company_id,external_system,status,meta) VALUES($1,$2,'operator-chat','running',$3)",
            )
            .bind(id)
            .bind(owner)
            .bind(json!({"fixture":"task_aware_tool_compression_live"}))
            .execute(&mut *tx)
            .await
            .context("seed isolated fixture run")?;
            tx.commit().await?;
        }
        let original = format!("start\n{}fn deadline() {{\n    let deadline = clock.now() + timeout;\n    cancel_at(deadline);\n}}\n{}",
            "αβγ unrelated source documentation\n".repeat(200),
            "αβγ exact original \"quoted\" evidence\n".repeat(200));
        let active_store = Arc::new(store(pool, company, run, session));
        let spilled = spill_tool_result(
            active_store.clone(),
            session,
            1,
            "read-live",
            &original,
            128,
        )
        .await
        .context("persist original through CompanyOsSpillStore")?;
        SpillStore::put(
            &*active_store,
            &spilled.locator,
            session,
            "read-live",
            &original,
        )
        .await
        .map_err(anyhow::Error::msg)
        .context("repeat identical persisted result")?;
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company).await?;
        let indexed: (Uuid, String, String, i32, String) = sqlx::query_as(
            "SELECT id,fil_one_bucket,fil_one_key,byte_size,metadata->>'content_digest' FROM company_blob_artifacts WHERE company_id=$1 AND run_id=$2 AND metadata->>'session_id'=$3 AND metadata->>'locator'=$4",
        ).bind(company).bind(run).bind(session).bind(&spilled.locator).fetch_one(&mut *tx).await?;
        ensure!(
            indexed.3 as usize == original.len(),
            "index must retain original byte size"
        );
        ensure!(
            indexed.4 == spilled.content_digest,
            "index must retain the source digest"
        );
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='agent_tool_result_spilled' AND subject_type='blob_artifact' AND subject_id=$2",
        ).bind(company).bind(indexed.0.to_string()).fetch_one(&mut *tx).await?;
        ensure!(
            receipt_count == 1,
            "idempotent persistence must own one governed receipt"
        );
        tx.commit().await?;
        ensure!(
            RecallStore::get(&*active_store, &spilled.locator)
                .await
                .map_err(anyhow::Error::msg)?
                == Some(original.clone()),
            "real S3 readback must recover the complete original"
        );

        let active = facade(store(pool, company, run, session), session).await?;
        let mut arguments = json!({"locator":spilled.locator,"expected_digest":spilled.content_digest,"offset_bytes":0,"max_bytes":4096});
        let mut reconstructed = String::new();
        let mut offset = 0;
        let mut page_count = 0;
        loop {
            arguments["offset_bytes"] = json!(offset);
            let result = execute(&active, &arguments).await;
            ensure!(
                result.success(),
                "real registry recall failed: {}",
                result.output
            );
            ensure!(
                result.output.len() <= 8192,
                "serialized page exceeded its bound"
            );
            let page: Value = serde_json::from_str(&result.output)?;
            let content = page["content"].as_str().context("exact page content")?;
            ensure!(content.len() <= 4096, "page exceeded requested byte bound");
            reconstructed.push_str(content);
            let next = page["next_offset_bytes"].as_u64().context("next offset")?;
            let eof = page["eof"].as_bool().context("end-of-output flag")?;
            ensure!(next > offset || eof, "non-final page made no progress");
            offset = next;
            page_count += 1;
            if eof {
                break;
            }
        }
        ensure!(
            page_count > 1 && reconstructed == original,
            "model-callable pages must reconstruct exact original UTF-8 bytes"
        );

        arguments["offset_bytes"] = json!(0);
        for denied in [
            facade(store(pool, other_company, run, session), session).await?,
            facade(store(pool, company, other_run, session), session).await?,
            facade(
                store(pool, company, run, "other-live-session"),
                "other-live-session",
            )
            .await?,
        ] {
            let result = execute(&denied, &arguments).await;
            ensure!(
                !result.success(),
                "another tenant, run or session recovered the original"
            );
            ensure!(
                !result.output.contains("exact original"),
                "refusal leaked original content"
            );
        }
        let wrong_session = store(pool, company, run, "other-live-session");
        ensure!(
            RecallStore::get(&wrong_session, &spilled.locator)
                .await
                .map_err(anyhow::Error::msg)?
                .is_none(),
            "index lookup must enforce its bound session independently"
        );
        arguments["expected_digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        ensure!(
            !execute(&active, &arguments).await.success(),
            "wrong expected digest was accepted"
        );

        // Change only this fixture's object, preserving length to specifically
        // exercise index-digest verification rather than a byte-count mismatch.
        let changed = format!("X{}", &original[1..]);
        let tampered = hyper_stigmergy::object_storage::put_spill_blob(
            company,
            &spilled.locator,
            changed.as_bytes(),
        )
        .await
        .map_err(anyhow::Error::msg)?;
        ensure!(
            tampered.bucket == indexed.1 && tampered.key == indexed.2,
            "tamper must address only the indexed fixture object"
        );
        let error = match RecallStore::get(&*active_store, &spilled.locator).await {
            Err(error) => error,
            Ok(_) => return Err(anyhow!("changed object must fail indexed integrity")),
        };
        ensure!(
            error.contains("digest mismatch"),
            "unexpected integrity refusal: {error}"
        );
        hyper_stigmergy::object_storage::put_spill_blob(
            company,
            &spilled.locator,
            original.as_bytes(),
        )
        .await
        .map_err(anyhow::Error::msg)?;
        ensure!(
            RecallStore::get(&*active_store, &spilled.locator)
                .await
                .map_err(anyhow::Error::msg)?
                == Some(original.clone()),
            "restored fixture original was not recallable"
        );
        verified_pipeline(pool, company, run, session, &original).await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires explicit fully migrated scratch database and real S3 configuration"]
    async fn company_store_live_postgres_s3_roundtrip_and_refusals() {
        assert_eq!(
            std::env::var("HSM_TOOL_COMPRESSION_LIVE_TEST").as_deref(),
            Ok("1"),
            "live checks require explicit opt-in"
        );
        let database_url = std::env::var("HSM_TOOL_COMPRESSION_LIVE_DATABASE_URL")
            .expect("provide isolated scratch database URL");
        let fixture_url = std::env::var("HSM_TOOL_COMPRESSION_LIVE_FIXTURE_DATABASE_URL")
            .expect("provide isolated scratch fixture-admin database URL");
        let runtime_target = url::Url::parse(&database_url).expect("valid runtime database URL");
        let fixture_target = url::Url::parse(&fixture_url).expect("valid fixture database URL");
        for target in [&runtime_target, &fixture_target] {
            assert!(
                matches!(
                    target.host_str(),
                    Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
                ),
                "live database checks require an isolated local endpoint"
            );
            assert!(
                target
                    .path()
                    .trim_start_matches('/')
                    .starts_with("company_compression_pilot_test_"),
                "refusing a URL without the dedicated scratch prefix"
            );
        }
        assert!(
            runtime_target.host_str() == fixture_target.host_str()
                && runtime_target.port() == fixture_target.port()
                && runtime_target.path() == fixture_target.path(),
            "runtime and fixture connections must target the same isolated scratch database"
        );
        assert!(
            runtime_target.username() != fixture_target.username(),
            "runtime and fixture administration require distinct LOGINs"
        );
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(&database_url)
            .await
            .unwrap_or_else(|_| panic!("could not connect to the isolated scratch database"));
        let database: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&pool)
            .await
            .expect("read database identity");
        assert!(
            database.starts_with("company_compression_pilot_test_"),
            "refusing a database without the dedicated scratch prefix"
        );
        let runtime_role: String = sqlx::query_scalar("SELECT current_user")
            .fetch_one(&pool)
            .await
            .expect("read effective runtime role");
        assert_eq!(
            runtime_role, "hsm_company_runtime",
            "live exercise requires the least-privilege runtime role"
        );
        let fixture_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&fixture_url)
            .await
            .unwrap_or_else(|_| panic!("could not connect to isolated fixture-admin database"));
        let fixture_database: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&fixture_pool)
            .await
            .expect("read fixture database identity");
        assert_eq!(
            fixture_database, database,
            "fixture admin must seed the same scratch database"
        );
        let s3 = hyper_stigmergy::object_storage::load_s3_config()
            .expect("valid local S3 fixture configuration required");
        let s3_target = url::Url::parse(&s3.endpoint).expect("valid local S3 endpoint");
        assert!(
            matches!(
                s3_target.host_str(),
                Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
            ),
            "live S3 checks require an isolated local endpoint"
        );
        let company = Uuid::new_v4();
        let other_company = Uuid::new_v4();
        let session = format!("live-compression-{}", Uuid::new_v4());
        eprintln!("isolated compression fixture: company={company}, session={session}");
        let outcome = AssertUnwindSafe(exercise(
            &pool,
            &fixture_pool,
            company,
            other_company,
            Uuid::new_v4(),
            Uuid::new_v4(),
            &session,
        ))
        .catch_unwind()
        .await;
        let objects: anyhow::Result<Vec<(String, String)>> = async {
            let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company).await?;
            let objects = sqlx::query_as(
            "SELECT fil_one_bucket,fil_one_key FROM company_blob_artifacts WHERE company_id=$1 AND artifact_type='agent_tool_result_spill' AND metadata->>'session_id'=$2",
        ).bind(company).bind(&session).fetch_all(&mut *tx).await?;
            tx.commit().await?;
            Ok(objects)
        }.await;
        let mut cleanup_errors = Vec::new();
        match objects {
            Ok(objects) => {
                for (bucket, key) in objects {
                    if let Err(error) =
                        hyper_stigmergy::object_storage::delete_object(&bucket, &key).await
                    {
                        cleanup_errors.push(error);
                    } else {
                        match hyper_stigmergy::object_storage::get_object(&bucket, &key, 1).await {
                            Err(error) if error.contains("not found") => {}
                            _ => cleanup_errors.push(
                                "deleted fixture object could not be verified missing".into(),
                            ),
                        }
                    }
                }
            }
            Err(_) => cleanup_errors
                .push("could not resolve this fixture's indexed objects for cleanup".into()),
        }
        pool.close().await;
        fixture_pool.close().await;
        assert!(
            cleanup_errors.is_empty(),
            "owned S3 object cleanup failed: {cleanup_errors:?}"
        );
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(error)) => panic!("live roundtrip failed after object cleanup: {error:#}"),
            Err(_) => panic!("live roundtrip panicked; indexed fixture objects were cleaned up"),
        }
    }
}
