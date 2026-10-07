//! Scope, schema, and dynamic-workflow regressions for Company OS tools.
//!
//! The registry facade keeps production tool implementations separate from
//! the live PostgreSQL and environment-sensitive test harness.

use super::*;
use crate::tools::company_tool_http::resolve_company_bearer;
use serde_json::json;
use sqlx::PgPool;
use std::ffi::OsString;
use std::sync::OnceLock;
use tokio::sync::Mutex;

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct EnvRestore {
    key: &'static str,
    prior: Option<OsString>,
}

impl EnvRestore {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let prior = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, prior }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        if let Some(value) = &self.prior {
            std::env::set_var(self.key, value);
        } else {
            std::env::remove_var(self.key);
        }
    }
}

#[test]
fn research_append_uses_the_committed_memory_id_and_body_digest() {
    let memory_id = uuid::Uuid::new_v4();
    let body = "persisted evidence body";
    let output = ToolOutput::success("created").with_metadata(json!({
        "response": json!({
            "entry": {
                "id": memory_id,
                "body": body,
                "source": "research_dag:retrieve_memory",
                "tags": ["research-run:run-1"]
            }
        })
        .to_string()
    }));

    let persisted =
        persisted_research_evidence_from_append(&output, "research_dag:retrieve_memory", "run-1")
            .expect("valid committed memory response");

    assert_eq!(persisted.memory_id, memory_id.to_string());
    assert_eq!(
        persisted.artifact_ref,
        format!("company-memory://{memory_id}")
    );
    assert_eq!(persisted.body_hash, research_body_hash(body));
}

#[tokio::test]
async fn research_route_refuses_ephemeral_evidence() {
    let output = CompanyRetrievalProgramRunTool::new()
        .execute(json!({
            "company_id": uuid::Uuid::new_v4(),
            "goal": "Produce a cited research answer",
            "intent": "research",
            "persist": false
        }))
        .await;

    assert!(!output.success);
    assert!(
        output
            .error
            .as_deref()
            .is_some_and(|error| error.contains("requires persist=true"))
    );
}

/// Without a bound cancellation scope the research DAG would hold an
/// orphan token nobody can cancel; the route must fail closed instead.
#[tokio::test]
async fn research_route_fails_closed_without_cancellation_scope() {
    let output = CompanyRetrievalProgramRunTool::new()
        .execute(json!({
            "company_id": uuid::Uuid::new_v4(),
            "goal": "Produce a cited research answer",
            "intent": "research"
        }))
        .await;

    assert!(!output.success);
    assert!(
        output
            .error
            .as_deref()
            .is_some_and(|error| error.contains("bound cancellation scope"))
    );
}

/// The research route interpolates company_id into ledger and evidence
/// reread URLs, so a non-UUID value (path traversal shapes included) must
/// be refused before any request is built.
#[tokio::test]
async fn research_route_refuses_non_uuid_company_id() {
    let output = CompanyRetrievalProgramRunTool::new()
        .execute(json!({
            "company_id": "acme/../../internal",
            "goal": "Produce a cited research answer",
            "intent": "research"
        }))
        .await;

    assert!(!output.success);
    assert!(
        output
            .error
            .as_deref()
            .is_some_and(|error| error.contains("must be a UUID"))
    );
}

#[tokio::test]
async fn research_call_inherits_caller_cancellation_scope() {
    let caller_cancellation = ResearchCancellationToken::new();
    let inherited = with_company_research_cancellation(caller_cancellation.clone(), async {
        research_cancellation_for_call()
    })
    .await
    .expect("scope must be visible inside the bound future");

    assert!(!inherited.is_cancelled());
    caller_cancellation.cancel();
    assert!(inherited.is_cancelled());
}

#[test]
fn durable_citation_support_requires_the_claim_in_reread_evidence() {
    let body = "Launch date is 2026-09-15. The approved budget remains $4M.";

    assert!(claim_is_extractively_supported(
        "Launch date is 2026-09-15.",
        body
    ));
    assert!(!claim_is_extractively_supported(
        "Launch date is 2026-09-16.",
        body
    ));
    assert!(!claim_is_extractively_supported("", body));
}

#[test]
fn durable_research_plan_ledger_preserves_dependencies_and_budgets() {
    let plan = ResearchPlan {
        steps: vec![
            ResearchStep {
                id: "planner".into(),
                kind: ResearchStepKind::Planner,
                dependencies: vec![],
                worker_identity: "planner-worker".into(),
                budget: StepBudget {
                    tool_calls: 0,
                    tokens: 100,
                },
            },
            ResearchStep {
                id: "retrieve".into(),
                kind: ResearchStepKind::Retrieval,
                dependencies: vec!["planner".into()],
                worker_identity: "retrieval-worker".into(),
                budget: StepBudget {
                    tool_calls: 2,
                    tokens: 300,
                },
            },
        ],
        budget: ResearchBudget {
            max_workers: 1,
            max_steps: 2,
            max_tool_calls: 2,
            max_tokens: 400,
            deadline: Duration::from_secs(30),
        },
    };

    let ledger = research_plan_ledger_value(&plan);
    assert_eq!(ledger["schema"], "hsm.company-os.research-plan/v1");
    assert_eq!(ledger["steps"][1]["dependencies"], json!(["planner"]));
    assert_eq!(ledger["steps"][1]["budget"]["tool_calls"], 2);
    assert_eq!(ledger["budget"]["deadline_ms"], 30_000);
}

#[sqlx::test(migrations = "./migrations")]
async fn research_evidence_append_and_independent_reread_round_trip(pool: PgPool) {
    let _guard = env_lock().lock().await;
    let _transport = EnvRestore::set(
        "HSM_COMPANY_API_BEARER_TOKEN",
        "research-round-trip-transport",
    );
    let state = crate::console::ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-research-reread"),
        Some(pool.clone()),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, crate::console::console_router(state))
            .await
            .unwrap();
    });
    let base = format!("http://{address}");
    let _base = EnvRestore::set("HSM_COMPANY_API_BASE", &base);
    let created = company_client()
        .post(format!("{base}/api/company/companies"))
        .bearer_auth("research-round-trip-transport")
        .json(&json!({
            "slug": "research-reread",
            "display_name": "Research Reread"
        }))
        .send()
        .await
        .expect("create research company through the authenticated bootstrap route");
    assert_eq!(created.status(), reqwest::StatusCode::CREATED);
    let created: Value = created
        .json()
        .await
        .expect("decode company bootstrap response");
    let company_id = created["company"]["id"]
        .as_str()
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
        .expect("bootstrap response carries the company id");
    let principal_token = created["bootstrap"]["governance"]["principal_token"]
        .as_str()
        .expect("bootstrap response carries the show-once principal token")
        .to_string();
    let _principal = EnvRestore::set("HSM_COMPANY_PRINCIPAL_TOKEN", &principal_token);

    let run_id = "integration-run";
    let source = "research_dag:retrieve_memory";
    let append = CompanyMemoryAppendTool::new()
        .execute(json!({
            "company_id": company_id,
            "scope": "shared",
            "title": "Durable research evidence",
            "body": "Evidence reread through the canonical memory API.",
            "tags": [format!("research-run:{run_id}")],
            "source": source,
            "kind": "general"
        }))
        .await;
    assert!(append.success, "{append:?}");
    let persisted = persisted_research_evidence_from_append(&append, source, run_id)
        .expect("append returns the committed memory identity and digest");
    let artifact_ref = persisted.artifact_ref.clone();
    let expected = Arc::new(tokio::sync::Mutex::new(HashMap::from([(
        artifact_ref.clone(),
        persisted,
    )])));
    let verifier = DurableResearchCitationVerifier {
        client: company_memory_http_client(),
        base: base.clone(),
        company_id: company_id.to_string(),
        expected,
    };
    let verdicts = verifier
        .verify(&EvidenceArtifact {
            artifact_ref: "company-research://integration-run/synthesis".into(),
            produced_by: "independent-synthesizer".into(),
            evidence: vec![EvidenceRef {
                artifact_ref: artifact_ref.clone(),
            }],
            citations: vec![
                Citation {
                    id: "citation-1".into(),
                    claim: "Evidence reread through the canonical memory API.".into(),
                    evidence: vec![EvidenceRef {
                        artifact_ref: artifact_ref.clone(),
                    }],
                },
                Citation {
                    id: "citation-unsupported".into(),
                    claim: "Evidence was never persisted.".into(),
                    evidence: vec![EvidenceRef { artifact_ref }],
                },
            ],
            citation_verdicts: vec![],
        })
        .await;

    assert_eq!(verdicts.len(), 2);
    assert!(verdicts[0].supported);
    assert_eq!(
        verdicts[0].reason_code,
        "durable_evidence_extractive_claim_verified"
    );
    assert!(!verdicts[1].supported);
    assert_eq!(
        verdicts[1].reason_code,
        "durable_evidence_does_not_extractively_support_claim"
    );

    let plan = ResearchPlan {
        steps: vec![ResearchStep {
            id: "planner".into(),
            kind: ResearchStepKind::Planner,
            dependencies: vec![],
            worker_identity: "planner-worker".into(),
            budget: StepBudget {
                tool_calls: 0,
                tokens: 100,
            },
        }],
        budget: ResearchBudget {
            max_workers: 1,
            max_steps: 1,
            max_tool_calls: 0,
            max_tokens: 100,
            deadline: Duration::from_secs(30),
        },
    };
    let ledger = DurableResearchWorkflowLedger::admit(
        company_memory_http_client(),
        base.clone(),
        company_id.to_string(),
        "durable-ledger-run".into(),
        "operator".into(),
        "Persist a queryable research DAG",
        json!({ "policy_version": "adaptive-retrieval/v1" }),
        &plan,
    )
    .await
    .expect("admit research plan through governed workflow transitions");
    ledger
        .settle(
            &json!({
                "schema": "hsm.company-os.research-report/v1",
                "run_id": "durable-ledger-run",
                "outcome": "Completed",
                "steps": [{ "step_id": "planner", "status": "Succeeded" }],
                "artifacts": []
            }),
            true,
        )
        .await
        .expect("settle the same durable research workflow");
    let durable = apply_company_bearer(company_memory_http_client().get(format!(
        "{base}/api/company/companies/{company_id}/workflows/{}",
        ledger.workflow_id
    )))
    .send()
    .await
    .expect("reread durable research workflow");
    assert_eq!(durable.status(), reqwest::StatusCode::OK);
    let durable: Value = durable.json().await.expect("decode durable workflow");
    assert_eq!(durable["workflow"]["phase"], "complete");
    assert_eq!(
        durable["workflow"]["step_data"]["plan"]["steps"][0]["step_id"],
        "planner"
    );
    assert_eq!(
        durable["workflow"]["step_data"]["report"]["outcome"],
        "Completed"
    );
    let transition_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_transitions WHERE workflow_id=$1",
    )
    .bind(uuid::Uuid::parse_str(&ledger.workflow_id).unwrap())
    .fetch_one(&pool)
    .await
    .expect("count durable research transitions");
    assert_eq!(transition_count, 3);

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company erasure cascades through research workflow and evidence state");
    let workflow_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_workflow_states WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count cascaded research workflows");
    let evidence_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count cascaded research evidence");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count cascaded research admission receipts");
    assert_eq!((workflow_count, evidence_count, receipt_count), (0, 0, 0));
    server.abort();
}

#[test]
fn agent_mail_schemas_never_accept_identity_claims() {
    let tools: Vec<Box<dyn Tool>> = vec![
        Box::new(CompanyAgentMailInboxTool::new()),
        Box::new(CompanyAgentMailReadTool::new()),
        Box::new(CompanyAgentMailSendTool::new()),
        Box::new(CompanyAgentMailAckTool::new()),
        Box::new(CompanyAgentMailOverdueTool::new()),
    ];
    for tool in tools {
        let schema = tool.parameters_schema();
        let properties = schema["properties"].as_object().expect("properties");
        assert!(
            !properties.contains_key("actor"),
            "{} accepts actor",
            tool.name()
        );
        assert!(
            !properties.contains_key("sender"),
            "{} accepts sender",
            tool.name()
        );
        assert!(
            !properties.contains_key("principal"),
            "{} accepts principal",
            tool.name()
        );
    }
}

#[test]
fn web_run_tool_exposes_verticals_and_never_accepts_conversation_input() {
    let tool = CompanyWebRunTool::new();
    assert_eq!(tool.name(), "company_web_run");
    let schema = tool.parameters_schema();
    let properties = schema["properties"].as_object().expect("properties");
    // The batched verticals are model-facing.
    for key in ["search_query", "finance", "weather", "time"] {
        assert!(properties.contains_key(key), "missing {key}");
    }
    // Conversation egress cannot be requested through the tool: there is
    // no `input` field, mirroring the wire type and the HTTP surface.
    assert!(
        !properties.contains_key("input"),
        "web.run tool must not accept conversation input"
    );
    // The domains filter carries its server-side-enforcement contract.
    let domains_desc =
        schema["properties"]["search_query"]["items"]["properties"]["domains"]["description"]
            .as_str()
            .unwrap_or_default();
    assert!(
        domains_desc.contains("authorized destinations"),
        "domains description must state server-side enforcement"
    );
}

#[tokio::test]
async fn web_run_tool_requires_company_scope() {
    let _guard = env_lock().lock().await;
    let prior_company = std::env::var("HSM_COMPANY_ID").ok();
    let prior_task = std::env::var("HSM_COMPANY_TASK_ID").ok();
    std::env::remove_var("HSM_COMPANY_ID");
    std::env::remove_var("HSM_COMPANY_TASK_ID");
    let out = CompanyWebRunTool::new()
        .execute(json!({ "search_query": [{ "q": "hsm" }] }))
        .await;
    assert!(!out.success, "must refuse without a resolvable company");
    let message = out.error.unwrap_or_default();
    assert!(
        message.contains("company_id"),
        "error names the missing scope: {message}"
    );
    if let Some(v) = prior_company {
        std::env::set_var("HSM_COMPANY_ID", v);
    }
    if let Some(v) = prior_task {
        std::env::set_var("HSM_COMPANY_TASK_ID", v);
    }
}

#[tokio::test]
async fn agent_mail_refuses_anonymous_runtime_identity() {
    let _guard = env_lock().lock().await;
    let prior_company = std::env::var("HSM_COMPANY_ID").ok();
    let prior_primary = std::env::var("HSM_COMPANY_PRINCIPAL_TOKEN").ok();
    let prior_alias = std::env::var("HSM_PRINCIPAL_TOKEN").ok();
    std::env::set_var("HSM_COMPANY_ID", uuid::Uuid::nil().to_string());
    std::env::remove_var("HSM_COMPANY_PRINCIPAL_TOKEN");
    std::env::remove_var("HSM_PRINCIPAL_TOKEN");

    let output = CompanyAgentMailInboxTool::new().execute(json!({})).await;
    assert!(!output.success);
    assert!(
        output
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("anonymous identity fallback is forbidden")
    );

    for (key, value) in [
        ("HSM_COMPANY_ID", prior_company),
        ("HSM_COMPANY_PRINCIPAL_TOKEN", prior_primary),
        ("HSM_PRINCIPAL_TOKEN", prior_alias),
    ] {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }
}

#[tokio::test]
async fn inject_company_tool_defaults_from_scope_without_mutating_process_environment() {
    let _guard = env_lock().lock().await;
    let _company_env = EnvRestore::set("HSM_COMPANY_ID", "ambient-company");
    let _task_env = EnvRestore::set("HSM_COMPANY_TASK_ID", "ambient-task");
    let (environment_during_scope, params) = with_company_tool_scope(
        "11111111-1111-1111-1111-111111111111",
        "22222222-2222-2222-2222-222222222222",
        async {
            let environment = (
                std::env::var("HSM_COMPANY_ID").expect("company environment stays readable"),
                std::env::var("HSM_COMPANY_TASK_ID").expect("task environment stays readable"),
            );
            let mut params = json!({
                "title": "Investigate build failure",
                "priority": 80,
                "due_at": "2026-05-22T17:00:00Z"
            });
            inject_company_tool_defaults(&mut params);
            (environment, params)
        },
    )
    .await;
    assert_eq!(
        environment_during_scope,
        ("ambient-company".to_string(), "ambient-task".to_string())
    );
    assert_eq!(
        std::env::var("HSM_COMPANY_ID").expect("company environment remains readable"),
        "ambient-company"
    );
    assert_eq!(
        std::env::var("HSM_COMPANY_TASK_ID").expect("task environment remains readable"),
        "ambient-task"
    );
    assert_eq!(
        params.get("company_id").and_then(|v| v.as_str()),
        Some("11111111-1111-1111-1111-111111111111")
    );
    assert_eq!(
        params.get("task_id").and_then(|v| v.as_str()),
        Some("22222222-2222-2222-2222-222222222222")
    );
}

#[tokio::test]
async fn concurrent_company_tool_scopes_do_not_cross_contaminate() {
    async fn scoped_params(company_id: &'static str, task_id: &'static str) -> Value {
        with_company_tool_scope(company_id, task_id, async move {
            tokio::task::yield_now().await;
            let mut params = json!({});
            inject_company_tool_defaults(&mut params);
            params
        })
        .await
    }

    let first = tokio::spawn(scoped_params("company-a", "task-a"));
    let second = tokio::spawn(scoped_params("company-b", "task-b"));
    let (first, second) = tokio::join!(first, second);
    let first = first.expect("first scope joins");
    let second = second.expect("second scope joins");
    assert_eq!(first["company_id"], "company-a");
    assert_eq!(first["task_id"], "task-a");
    assert_eq!(second["company_id"], "company-b");
    assert_eq!(second["task_id"], "task-b");
}

#[tokio::test]
async fn verified_principal_overrides_model_actor_inside_tool_scope() {
    let principal = crate::harness::PrincipalRef::verified(
        "agent:trusted",
        None::<String>,
        ["company_os:tasks"],
        Some("operator:owner"),
    );
    let actor = with_company_tool_principal(Some(principal), async {
        resolve_actor(&json!({ "actor": "agent:forged" }))
    })
    .await;
    assert_eq!(actor, "agent:trusted");
}

#[tokio::test]
async fn concurrent_principal_scopes_do_not_cross_contaminate() {
    async fn scoped_actor(principal: &'static str) -> String {
        let principal = crate::harness::PrincipalRef::verified(
            principal,
            None::<String>,
            std::iter::empty::<String>(),
            None::<String>,
        );
        with_company_tool_principal(Some(principal), async move {
            tokio::task::yield_now().await;
            resolve_actor(&json!({ "actor": "model-supplied" }))
        })
        .await
    }

    let first = tokio::spawn(scoped_actor("agent:first"));
    let second = tokio::spawn(scoped_actor("agent:second"));
    let (first, second) = tokio::join!(first, second);
    assert_eq!(first.expect("first principal scope joins"), "agent:first");
    assert_eq!(
        second.expect("second principal scope joins"),
        "agent:second"
    );
}

#[test]
fn integration_import_auth_uses_operator_and_governance_credentials() {
    let (operator, principal) = resolve_company_console_auth(|key| match key {
        "OPERATOR_SECRET" => Some("operator-secret".to_string()),
        "HSM_OPERATOR_SECRET" => Some("operator-fallback".to_string()),
        "HSM_COMPANY_PRINCIPAL_TOKEN" => Some("principal-token".to_string()),
        "HSM_PRINCIPAL_TOKEN" => Some("principal-fallback".to_string()),
        _ => None,
    });
    assert_eq!(operator.as_deref(), Some("operator-secret"));
    assert_eq!(principal.as_deref(), Some("principal-token"));

    let request = apply_company_console_auth_values(
        company_client().post("http://127.0.0.1:3050/api/integrations-discovery/import"),
        operator.as_deref(),
        principal.as_deref(),
    )
    .build()
    .expect("build authenticated import request");
    assert_eq!(
        request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer operator-secret")
    );
    assert_eq!(
        request
            .headers()
            .get("x-hsm-principal-token")
            .and_then(|value| value.to_str().ok()),
        Some("principal-token")
    );
}

#[test]
fn company_http_tools_prefer_the_canonical_server_bearer() {
    let token = resolve_company_bearer(|key| match key {
        "HSM_COMPANY_API_BEARER_TOKEN" => Some("canonical-bearer".to_string()),
        "HSM_COMPANY_API_TOKEN" => Some("fallback-bearer".to_string()),
        _ => None,
    });
    assert_eq!(token.as_deref(), Some("canonical-bearer"));

    // The retired bare `HSM_COMPANY_API_BEARER` alias must no longer resolve.
    let legacy_only = resolve_company_bearer(|key| {
        (key == "HSM_COMPANY_API_BEARER").then(|| "legacy-bearer".to_string())
    });
    assert_eq!(legacy_only, None);

    let principal = resolve_company_principal(|key| match key {
        "HSM_COMPANY_PRINCIPAL_TOKEN" => Some("principal-token".to_string()),
        "HSM_PRINCIPAL_TOKEN" => Some("principal-fallback".to_string()),
        _ => None,
    });
    let request = apply_company_api_auth_values(
        company_client().post("http://127.0.0.1:3847/api/company/companies/example/tasks"),
        token.as_deref(),
        principal.as_deref(),
    )
    .build()
    .expect("build authenticated Company OS request");
    assert_eq!(
        request
            .headers()
            .get(reqwest::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer canonical-bearer")
    );
    assert_eq!(
        request
            .headers()
            .get("x-hsm-principal-token")
            .and_then(|value| value.to_str().ok()),
        Some("principal-token")
    );
}

#[tokio::test]
async fn workspace_session_create_get_close_round_trip() {
    let _guard = env_lock().lock().await;
    let dir = tempfile::tempdir().expect("tempdir");
    std::env::set_var("HSM_COMPANY_EPHEMERAL_SESSION_ROOT", dir.path());
    let tool = CompanyWorkspaceSessionRunTool::new();
    let created = tool
        .execute(json!({
            "action": "create",
            "session_id": "unit-session",
            "purpose": "test",
            "ttl_secs": 60
        }))
        .await;
    assert!(created.success, "{created:?}");
    let meta = created.metadata.as_ref().expect("metadata");
    let session = meta.get("session").expect("session");
    assert_eq!(session.get("status").and_then(|v| v.as_str()), Some("open"));
    assert_eq!(
        session.get("schema").and_then(|v| v.as_str()),
        Some("hsm.company_os.workspace_session.v1")
    );

    let loaded = tool
        .execute(json!({"action": "get", "session_id": "unit-session"}))
        .await;
    assert!(loaded.success, "{loaded:?}");

    let closed = tool
        .execute(json!({"action": "close", "session_id": "unit-session"}))
        .await;
    assert!(closed.success, "{closed:?}");
    let closed_meta = closed.metadata.as_ref().expect("closed metadata");
    assert_eq!(
        closed_meta
            .get("session")
            .and_then(|s| s.get("status"))
            .and_then(|v| v.as_str()),
        Some("closed")
    );
    std::env::remove_var("HSM_COMPANY_EPHEMERAL_SESSION_ROOT");
}

#[tokio::test]
async fn dynamic_workflow_plan_returns_typed_artifact() {
    let tool = CompanyDynamicWorkflowRunTool::new();
    let out = tool
        .execute(json!({
            "action": "plan",
            "goal": "Verify every factual claim in the launch report against source evidence",
            "items": ["claim one", "claim two"],
            "persist": false
        }))
        .await;
    assert!(out.success, "{out:?}");
    let artifact = out
        .metadata
        .as_ref()
        .and_then(|m| m.get("artifact"))
        .expect("artifact");
    assert_eq!(
        artifact.get("schema").and_then(|v| v.as_str()),
        Some("hsm.company_os.dynamic_workflow.v1")
    );
    assert_eq!(
        artifact.get("pattern").and_then(|v| v.as_str()),
        Some("adversarial_verification")
    );
    assert_eq!(
        artifact
            .get("safety")
            .and_then(|v| v.get("no_auto_swarm"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );
}

#[test]
fn memory_append_reports_quarantine_as_not_stored() {
    let (message, state) = memory_append_success_summary(
        202,
        r#"{"candidate_id":"7c1f5a52-0000-4000-8000-000000000001","memory_id":null,"evidence_state":"candidate"}"#,
    );
    assert_eq!(state, "candidate", "a 202 reply is a held candidate");
    assert!(
        message.starts_with("memory NOT stored"),
        "the model must not read a quarantined write as created: {message}"
    );
    assert!(
        message.contains("7c1f5a52-0000-4000-8000-000000000001"),
        "the candidate id lets a reviewer find the held write: {message}"
    );
    assert!(!message.contains("created"), "{message}");
}

#[test]
fn memory_append_reports_stored_entry_id() {
    let (message, state) = memory_append_success_summary(
        201,
        r#"{"entry":{"id":"0f3c2a10-0000-4000-8000-000000000002","title":"t"}}"#,
    );
    assert_eq!(state, "asserted");
    assert_eq!(
        message,
        "memory entry stored as 0f3c2a10-0000-4000-8000-000000000002 (201)"
    );
}

/// `company_memory_consolidate` validates its inputs before any request, so a
/// malformed call never reaches the API (and needs no network here).
#[tokio::test]
async fn memory_consolidate_rejects_malformed_calls_before_any_request() {
    let tool = CompanyMemoryConsolidateTool::new();
    assert_eq!(tool.name(), "company_memory_consolidate");
    let company_id = "00000000-0000-0000-0000-000000000001";
    let cases = [
        (json!({ "company_id": company_id, "title": "t", "body": "b" }), "candidate_id required"),
        (
            json!({ "company_id": company_id, "candidate_id": "not-a-uuid", "title": "t", "body": "b" }),
            "must be a UUID",
        ),
        (
            json!({ "company_id": company_id, "candidate_id": company_id, "title": " ", "body": "b" }),
            "title and body required",
        ),
    ];
    for (params, expected) in cases {
        let out = tool.execute(params.clone()).await;
        assert!(!out.success, "accepted {params}");
        let message = out.error.unwrap_or_default();
        assert!(
            message.contains(expected),
            "{params}: expected `{expected}` in `{message}`"
        );
    }
    let schema = tool.parameters_schema();
    assert_eq!(schema["required"], json!(["candidate_id", "title", "body"]));
}

/// Serves the Company OS routes a delegation touches, with a finished child
/// run whose event log head is `high_water_seq`. Records each events query.
async fn delegation_fixture(
    high_water_seq: i64,
    events: Value,
) -> (String, Arc<Mutex<Vec<String>>>) {
    use axum::extract::{Path, RawQuery};
    use axum::routing::{get, post};

    let queries = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&queries);
    let app = axum::Router::new()
        .route(
            "/api/company/companies/:company_id/runs/:parent_run_id/subagents",
            post(|| async {
                axum::Json(json!({
                    "spawn_id": "11111111-1111-4111-8111-111111111111",
                    "child_task_id": "22222222-2222-4222-8222-222222222222",
                }))
            }),
        )
        .route(
            "/api/company/companies/:company_id/subagent-spawns/:spawn_id/execute",
            post(|| async {
                axum::Json(json!({ "run_id": "33333333-3333-4333-8333-333333333333" }))
            }),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id",
            get(|| async {
                axum::Json(json!({ "run": { "status": "success", "summary": "child report" } }))
            }),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/execution-events",
            get(
                move |Path((_, run_id)): Path<(String, String)>, RawQuery(query): RawQuery| {
                    let seen = Arc::clone(&seen);
                    let events = events.clone();
                    async move {
                        seen.lock().await.push(query.unwrap_or_default());
                        axum::Json(json!({
                            "run_id": run_id,
                            "events": events,
                            "high_water_seq": high_water_seq,
                        }))
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    (format!("http://{address}"), queries)
}

#[tokio::test]
async fn delegated_child_receipt_points_at_the_child_log_it_summarizes() {
    let _guard = env_lock().lock().await;
    let (base, _queries) = delegation_fixture(7, json!([])).await;
    let _base = EnvRestore::set("HSM_COMPANY_API_BASE", &base);
    let company_id = "44444444-4444-4444-8444-444444444444";

    let output = CompanyDelegateSubagentTool::new()
        .execute(json!({
            "company_id": company_id,
            "role": "scout",
            "directive": "Map the summary tree modules.",
            "parent_run_id": "55555555-5555-4555-8555-555555555555",
            "wait_for_completion": true,
            "wait_timeout_s": 5,
        }))
        .await;

    assert!(output.success, "{output:?}");
    let receipt: Value = serde_json::from_str(&output.result).expect("receipt JSON");
    assert_eq!(receipt["summary"], "child report");
    assert_eq!(
        receipt["log_reference"],
        json!({
            "schema": "hsm.company_os.run_log_reference.v1",
            "source": "run_execution_events",
            "company_id": company_id,
            "run_id": "33333333-3333-4333-8333-333333333333",
            "after_seq": 0,
            "through_seq": 7,
        }),
        "receipt must carry the child's log bounds: {receipt}"
    );
}

#[tokio::test]
async fn run_log_read_pages_within_the_receipt_bounds() {
    let _guard = env_lock().lock().await;
    let long_text = "x".repeat(RUN_LOG_READ_PAYLOAD_CHARS * 2);
    let (base, queries) = delegation_fixture(
        9,
        json!([
            { "event_seq": 3, "event_type": "tool_complete", "tool_name": "grep", "payload": { "out": long_text } },
            { "event_seq": 4, "event_type": "tool_complete", "tool_name": "read", "payload": null },
        ]),
    )
    .await;
    let _base = EnvRestore::set("HSM_COMPANY_API_BASE", &base);

    let output = CompanyRunLogReadTool::new()
        .execute(json!({
            "log_reference": {
                "schema": "hsm.company_os.run_log_reference.v1",
                "source": "run_execution_events",
                "company_id": "44444444-4444-4444-8444-444444444444",
                "run_id": "33333333-3333-4333-8333-333333333333",
                "after_seq": 2,
                "through_seq": 6,
            },
            "limit": 2,
        }))
        .await;

    assert!(output.success, "{output:?}");
    assert_eq!(
        queries.lock().await.as_slice(),
        ["after_seq=2&limit=2&through_seq=6"],
        "the reference's bounds must reach the server"
    );
    let page: Value = serde_json::from_str(&output.result).expect("page JSON");
    assert_eq!(
        page["next_after_seq"], 4,
        "more events remain before through_seq: {page}"
    );
    let first_payload = page["events"][0]["payload"]
        .as_str()
        .expect("truncated payload");
    assert!(
        first_payload.ends_with("… [truncated]")
            && first_payload.chars().count() < RUN_LOG_READ_PAYLOAD_CHARS + 20,
        "large payloads are cut to a bounded excerpt"
    );
    assert_eq!(page["events"][1]["tool_name"], "read");
}
