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
    assert!(output
        .error
        .as_deref()
        .is_some_and(|error| error.contains("requires persist=true")));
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
    assert!(output
        .error
        .as_deref()
        .is_some_and(|error| error.contains("bound cancellation scope")));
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
    assert!(output
        .error
        .as_deref()
        .is_some_and(|error| error.contains("must be a UUID")));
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
    let root_owner: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='owner'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let worker_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) \
     VALUES($1,'research-worker','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let principal_token = format!("hsmp_research_round_trip_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO company_principal_tokens \
       (company_id,principal,token_hash,created_by,principal_kind,principal_id) \
     VALUES($1,'research-worker',$2,'owner','company_agent',$3)",
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(&principal_token))
    .bind(worker_id)
    .execute(&pool)
    .await
    .unwrap();
    for scope in [
        crate::company_os::work_package_governance::SCOPE_MEMORY,
        crate::company_os::work_package_governance::SCOPE_WORKFLOW,
    ] {
        sqlx::query(
            "INSERT INTO company_delegations \
           (company_id,grantor,grantee,action_scope,expires_at, \
            grantor_kind,grantor_id,grantee_kind,grantee_id) \
         VALUES($1,'owner','research-worker',$2,now()+interval '1 hour', \
                'company_agent',$3,'company_agent',$4)",
        )
        .bind(company_id)
        .bind(scope)
        .bind(root_owner)
        .bind(worker_id)
        .execute(&pool)
        .await
        .unwrap();
    }
    crate::company_os::attest_memory_human_for_tests(&pool, company_id, "research-worker").await;
    let _principal = EnvRestore::set("HSM_COMPANY_PRINCIPAL_TOKEN", &principal_token);

    with_company_tool_scope(company_id.to_string(), "", async {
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

        // Human review authorities are immutable retained evidence. Tenant
        // erasure must refuse rather than cascade through that authority.
        let retained_counts: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM company_workflow_states WHERE company_id=$1), \
                    (SELECT count(*) FROM company_memory_entries WHERE company_id=$1), \
                    (SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1)",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count retained research state before refused erasure");
        assert!(retained_counts.0 > 0 && retained_counts.1 > 0 && retained_counts.2 > 0);
        let erasure = sqlx::query("DELETE FROM companies WHERE id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect_err("company erasure must retain immutable human review authority");
        assert_eq!(
            erasure
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("23503"),
            "erasure must refuse at the retained-authority foreign-key fence"
        );
        let workflow_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_workflow_states WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("count retained research workflows");
        let evidence_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("count retained research evidence");
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count retained research admission receipts");
        assert_eq!(
            (workflow_count, evidence_count, receipt_count),
            retained_counts,
            "refused erasure must preserve research state and admission evidence"
        );
    })
    .await;
    server.abort();
    let _ = server.await;
}

#[test]
fn agent_mail_schemas_never_accept_identity_claims() {
    let tools: Vec<Box<dyn Tool>> = vec![
        Box::new(CompanyAgentMailInboxTool::new()),
        Box::new(CompanyAgentMailReadTool::new()),
        Box::new(CompanyAgentMailSendTool::new()),
        Box::new(CompanyAgentMailAckTool::new()),
        Box::new(CompanyAgentMailOverdueTool::new()),
        Box::new(CompanyChatHistoryZoomTool::new()),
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
    let domains_desc = schema["properties"]["search_query"]["items"]["properties"]["domains"]
        ["description"]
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
    assert!(output
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("anonymous identity fallback is forbidden"));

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
        (
            json!({ "company_id": company_id, "title": "t", "body": "b" }),
            "candidate_id required",
        ),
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

#[tokio::test]
async fn completed_delegation_receipt_carries_the_child_log_reference() {
    use axum::extract::{Path, Query};
    use axum::routing::{get, post};

    let _guard = env_lock().lock().await;
    let company_id = uuid::Uuid::new_v4().to_string();
    let parent_run_id = uuid::Uuid::new_v4().to_string();
    let child_run_id = uuid::Uuid::new_v4().to_string();
    let child_task_id = uuid::Uuid::new_v4().to_string();
    let spawn_id = uuid::Uuid::new_v4().to_string();

    // A stub Company OS that reports a finished child whose append-only
    // ledger has advanced to sequence 7.
    let spawn = json!({"spawn_id": spawn_id, "child_task_id": child_task_id});
    let dispatched = json!({"run_id": child_run_id});
    let router = axum::Router::new()
        .route(
            "/api/company/companies/:company_id/runs/:run_id/subagents",
            post(move || async move { axum::Json(spawn) }),
        )
        .route(
            "/api/company/companies/:company_id/subagent-spawns/:spawn_id/execute",
            post(move || async move { axum::Json(dispatched) }),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id",
            get(|| async {
                axum::Json(json!({"run": {"status": "success", "summary": "child finished"}}))
            }),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/execution-events",
            get(
                |Path((_, run_id)): Path<(String, String)>,
                 Query(query): Query<HashMap<String, String>>| async move {
                    let events: Vec<Value> = if query.get("limit").map(String::as_str) == Some("0")
                    {
                        Vec::new()
                    } else {
                        vec![json!({"event_seq": 1, "event_type": "provider_output"})]
                    };
                    axum::Json(json!({
                        "run_id": run_id,
                        "events": events,
                        "last_seq": null,
                        "high_water_seq": 7,
                    }))
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let _base = EnvRestore::set("HSM_COMPANY_API_BASE", format!("http://{address}"));

    let out = CompanyDelegateSubagentTool::new()
        .execute(json!({
            "company_id": company_id,
            "parent_run_id": parent_run_id,
            "role": "researcher",
            "directive": "Summarize the evidence",
            "wait_for_completion": true,
            "wait_timeout_s": 5,
        }))
        .await;
    server.abort();
    assert!(out.success, "delegation should succeed: {out:?}");

    let receipt: Value =
        serde_json::from_str(&out.result).expect("delegation result is a JSON receipt");
    assert_eq!(
        receipt["schema"], "hsm.company_os.delegated_child_receipt.v1",
        "receipt: {receipt}"
    );
    assert_eq!(
        receipt["log_reference"],
        json!({
            "schema": "hsm.company_os.run_log_reference.v1",
            "source": "run_execution_events",
            "company_id": company_id,
            "run_id": child_run_id,
            "after_seq": 0,
            "through_seq": 7,
        }),
        "the receipt must name the child's company-scoped log through its captured high-water mark"
    );
    assert_eq!(
        out.metadata.as_ref().map(|metadata| &metadata["receipt"]),
        Some(&receipt),
        "metadata must carry the same receipt, log reference included"
    );
    assert!(
        !out.result.contains("provider_output"),
        "child events must not be copied into the parent's receipt: {}",
        out.result
    );
}

#[test]
fn company_web_search_renders_provenance_before_the_hits() {
    let body = json!({
        "provider": "brave",
        "evidence_ref": "web_search_evidence:abc",
        "cache": {"status": "hit"},
        "hits": [
            {"rank": 1, "title": "Rust", "url": "https://rust-lang.org", "content": "A language"},
            {"rank": 2, "title": "Docs", "url": "https://docs.rs", "content": ""}
        ]
    });
    assert_eq!(
        format_web_search_result(&body).expect("readable result"),
        "2 results via brave (cache hit). Cite as web_search_evidence:abc.\n\n\
         1. Rust\n   URL: https://rust-lang.org\n   A language\n\n\
         2. Docs\n   URL: https://docs.rs\n\n"
    );
    assert!(format_web_search_result(&json!({"provider": "brave"})).is_err());
}

#[tokio::test]
async fn company_web_search_rejects_bad_input_before_any_request() {
    let tool = CompanyWebSearchTool::new();
    let empty = tool.execute(json!({"query": "  "})).await;
    assert!(!empty.success);
    assert_eq!(
        empty.error.as_deref(),
        Some("company_web_search: query is required")
    );
    let freshness = tool
        .execute(json!({"query": "q", "freshness": "hourly"}))
        .await;
    assert!(!freshness.success);
    assert_eq!(
        freshness.error.as_deref(),
        Some("company_web_search: freshness must be news or stable")
    );
}

#[test]
fn a_task_deadline_is_optional_and_cannot_be_a_past_day() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-23T18:00:00Z")
        .expect("fixed time")
        .with_timezone(&chrono::Utc);
    let due = |value: &str| {
        stated_due_at(&json!({ "due_at": value }), now).map(|due| due.map(str::to_owned))
    };

    assert_eq!(stated_due_at(&json!({}), now), Ok(None));
    assert_eq!(due("  "), Ok(None));
    for stated in ["2026-12-23T09:00:00Z", "2027-01-15T17:00:00Z"] {
        assert_eq!(due(stated), Ok(Some(stated.to_string())));
    }
    let refusal = due("2026-05-22T17:00:00Z").expect_err("a past day is refused");
    assert!(refusal.contains("today is 2026-12-23"), "{refusal}");
}

#[test]
fn creating_a_task_does_not_demand_a_deadline() {
    let schema = CompanyCreateTaskTool::new().parameters_schema();
    assert_eq!(schema["required"], json!(["title", "priority"]));
}

#[tokio::test]
async fn a_past_deadline_stops_a_task_update_before_any_write() {
    let output = CompanyUpdateTaskTool::new()
        .execute(json!({
            "task_id": "22222222-2222-2222-2222-222222222222",
            "state": "done",
            "due_at": "2020-01-01T00:00:00Z"
        }))
        .await;
    assert!(!output.success);
    let error = output.error.unwrap_or_default();
    assert!(error.contains("is in the past"), "{error}");
}
