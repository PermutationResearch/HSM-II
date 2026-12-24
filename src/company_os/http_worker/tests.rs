use super::*;
use crate::tools::{Tool, ToolCall, ToolOutput};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

mod personal_recovery_tests;
mod prepared_knowledge_tests;
mod settlement_projection_regression_tests;
mod snapshot_tenant_regression_tests;
mod task_authority_trigger_tests;

#[test]
fn canonical_worker_actor_is_bound_to_the_attested_principal() {
    let mut body = ExecuteTaskWorkerBody {
        actor: Some("caller-claimed-actor".into()),
        ..Default::default()
    };
    let context = VerifiedTurnContext {
        principal: crate::harness::PrincipalRef::verified(
            "verified-principal",
            Some("token-ref"),
            ["company_os:tasks"],
            None::<String>,
        ),
        enforce_scopes: true,
        governance: json!({}),
    };

    bind_attested_worker_actor(&mut body, &context);

    assert_eq!(body.actor.as_deref(), Some("verified-principal"));
}

#[test]
fn execution_intent_payload_excludes_actor_and_recovery_controls() {
    let body = ExecuteTaskWorkerBody {
        actor: Some("caller-claim".into()),
        prompt: Some("inspect".into()),
        resume_if_stale: true,
        ..Default::default()
    };

    let payload = execute_worker_intent_payload(&body);

    assert_eq!(payload["prompt"], "inspect");
    assert!(payload.get("actor").is_none());
    assert!(payload.get("resume_if_stale").is_none());
}

#[test]
fn execution_intent_identity_includes_prepared_knowledge_only_when_supplied() {
    let mut body = ExecuteTaskWorkerBody::default();
    let legacy = execute_worker_intent_payload(&body);
    assert!(
        legacy.get("prepared_knowledge").is_none(),
        "preserve historical retry identity"
    );
    body.prepared_knowledge = Some(json!({"snapshot_digest":"first"}));
    let first = execute_worker_intent_payload(&body);
    assert_eq!(
        first["prepared_knowledge"],
        body.prepared_knowledge.clone().unwrap()
    );
    body.prepared_knowledge = Some(json!({"snapshot_digest":"second"}));
    assert_ne!(first, execute_worker_intent_payload(&body));
}

#[test]
fn candidate_evaluation_envelope_preserves_exact_exposure_on_recovery() {
    let body = "Use the settled receipt.\n".to_owned();
    let candidate = hsm_api_contract::TraceSkillCandidate {
        promotion_id: Uuid::new_v4(),
        company_id: Uuid::new_v4(),
        task_id: Uuid::new_v4(),
        slug: "receipt-candidate".into(),
        body_digest: format!("{:x}", Sha256::digest(body.as_bytes())),
        body,
    };
    let mut envelope = test_native_worker_execution_envelope(
        "operator",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
    );
    envelope.skill_slug = candidate.slug.clone();
    envelope.skill_instruction_block = candidate.instruction_block();
    envelope.prompt_raw = format!("Task\n{}", envelope.skill_instruction_block);
    envelope.prompt_digest = format!(
        "sha256:{:x}",
        Sha256::digest(envelope.prompt_raw.as_bytes())
    );
    envelope.effective_prompt_receipt = Some(
        super::super::prompt_receipts::EffectivePromptReceipt::new(
            "native_worker",
            envelope.prompt_raw.as_bytes(),
            &[],
        )
        .unwrap(),
    );
    envelope.trace_skill_candidate = Some(candidate.clone());
    let restored: NativeWorkerExecutionEnvelope =
        serde_json::from_value(serde_json::to_value(&envelope).unwrap()).unwrap();
    assert_eq!(
        restored.trace_skill_candidate,
        Some(candidate.clone()),
        "run envelope must survive the request's HTTP-only serde skip"
    );
    restored.validate(&restored.digest().unwrap()).unwrap();
    envelope.skill_instruction_block = "later catalog revision".into();
    assert!(
        envelope.validate(&envelope.digest().unwrap()).is_err(),
        "a freshly hashed envelope must still prove exact candidate prompt exposure"
    );
    let mut request = ExecuteTaskWorkerBody::default();
    let ordinary = execute_worker_intent_payload(&request);
    request.trace_skill_candidate = Some(candidate);
    assert_ne!(
        ordinary,
        execute_worker_intent_payload(&request),
        "candidate bytes must participate in dispatch replay identity"
    );
}

fn test_worker_execution_intent(
    company_id: Uuid,
    task_id: Uuid,
    idempotency_key: &str,
    prompt: &str,
    principal: &str,
    token_ref: &str,
    scopes: &[&str],
) -> super::super::execution_intent::NormalizedExecutionIntent {
    let payload = execute_worker_intent_payload(&ExecuteTaskWorkerBody {
        prompt: Some(prompt.to_string()),
        ..Default::default()
    });
    super::super::execution_intent::ExecutionIntents
        .normalize(
            super::super::execution_intent::AttestedEntry::http(
                company_id,
                principal,
                "company_agent:00000000-0000-4000-8000-000000000001",
                Some(token_ref.to_string()),
                scopes.iter().map(|scope| (*scope).to_string()).collect(),
                None,
                None,
            ),
            super::super::execution_intent::IntentProposal {
                operation: &super::super::execution_intent::EXECUTE_WORKER_OPERATION,
                target: super::super::execution_intent::IntentTarget::Work { work_id: task_id },
                idempotency_key: Some(idempotency_key),
                correlation: super::super::execution_intent::CorrelationHints {
                    causation_id: Some(Uuid::new_v4()),
                    correlation_id: Some(Uuid::new_v4()),
                },
                actor_claim: Some(principal),
                budget: super::super::execution_intent::BudgetRequest::GovernedDefault,
                payload: &payload,
            },
        )
        .expect("normalize test worker execution intent")
}

fn test_worker_envelope_with_intent(
    intent: &super::super::execution_intent::NormalizedExecutionIntent,
    actor: &str,
) -> NativeWorkerExecutionEnvelope {
    let mut envelope = test_native_worker_execution_envelope(
        actor,
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    );
    envelope.execution_intent = Some(intent.stable_projection());
    envelope
}

fn test_worker_turn_context(principal: &str, token_ref: &str) -> VerifiedTurnContext {
    VerifiedTurnContext {
        principal: crate::harness::PrincipalRef::verified(
            principal,
            Some(token_ref),
            ["company_os:tasks"],
            None::<String>,
        ),
        enforce_scopes: true,
        governance: json!({}),
    }
}

#[tokio::test]
async fn native_lease_loss_signal_preempts_and_drops_the_active_worker_future() {
    struct DropProbe(Arc<AtomicBool>);
    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let lost = Arc::new(AtomicBool::new(false));
    let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
    let (_cancel_requested_tx, cancel_requested_rx) = tokio::sync::watch::channel(false);
    let mut heartbeat = NativeWorkerLeaseHeartbeat {
        lost,
        lost_tx,
        lost_rx,
        cancel_requested_rx,
        handle: Some(tokio::spawn(std::future::pending())),
    };
    let dropped = Arc::new(AtomicBool::new(false));
    let work_dropped = dropped.clone();
    let probe = DropProbe(work_dropped);
    let mut work = Box::pin(async move {
        let _probe = probe;
        std::future::pending::<()>().await;
    });
    heartbeat.signal_loss_for_test();
    tokio::select! {
        _ = heartbeat.cancelled() => {}
        _ = &mut work => panic!("pending worker unexpectedly completed"),
    }
    drop(work);
    assert!(dropped.load(Ordering::SeqCst));
    heartbeat.shutdown().await;
}

#[test]
fn unattended_worker_prompt_requires_exact_context_evidence() {
    let company_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    let prompt = company_worker_exec_identity_markdown(
        "auto-worker",
        company_id,
        task_id,
        run_id,
        "sha256:exact-context",
    );
    assert!(prompt.contains("[evidence:context:sha256:exact-context]"));
    assert!(prompt.contains(&format!("[evidence:tool_trace:{run_id}]")));
    assert!(prompt.contains("Unknown, invented, or unrecorded references fail terminal success"));
}

#[test]
fn worker_prompt_enforces_the_company_os_operator_contract() {
    let prompt = company_worker_exec_identity_markdown(
        "operator",
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        "sha256:operator-contract",
    );

    for phase in [
        "**Identify**",
        "**Understand**",
        "**Govern**",
        "**Simulate**",
        "**Authorize**",
        "**Execute**",
        "**Verify**",
        "**Record**",
    ] {
        assert!(prompt.contains(phase), "missing operator phase: {phase}");
    }
    assert!(prompt.contains("Never manufacture `confirm=true`"));
    assert!(prompt.contains("successful tool response alone does not prove"));
    assert!(prompt.contains("For a read-only question"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn object_id_worker_admission_rejects_foreign_company_task(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-admission','worker-admission') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-admission-foreign','worker-admission-foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,priority,display_number)
           VALUES($1,'foreign task','open',1,1) RETURNING id"#,
    )
    .bind(foreign_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/worker-admission"),
        Some(pool),
    );
    let bootstrap = super::super::work_package_api::bootstrap_owner_principal(
        state.company_db.as_ref().unwrap(),
        company_id,
        true,
    )
    .await
    .unwrap();
    let owner_token = bootstrap["principal_token"].as_str().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        owner_token.parse().unwrap(),
    );
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "owner".to_string(),
        platform_authority: false,
    };
    let denied = admitted_task_company(&state, &headers, &admission, task_id)
        .await
        .unwrap_err();
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn active_runtime_policy_actually_controls_worker_memory_injection(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('runtime-memory-switch','Runtime Memory Switch') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Memory task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','Policy memory','runtime-memory-secret')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let policy_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_policy_versions
           (company_id,version,title,policy,evidence,activated_by,is_active)
           VALUES($1,'memory-off','Memory off','{"memory_injection_enabled":false}','{}','test',true)
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title,specification,checked_out_by,owner_persona,
                  company_id,goal_ancestry,context_notes,capability_refs,
                  primary_goal_id,parent_task_id,requires_human
           FROM tasks WHERE id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let suppressed = build_worker_context_prefix(&pool, &task, "worker").await;
    assert!(suppressed.contains("Omitted by the active RuntimePolicy"));
    assert!(!suppressed.contains("runtime-memory-secret"));

    sqlx::query(
        r#"WITH retired AS (UPDATE runtime_policy_versions SET is_active=false WHERE id=$1 RETURNING company_id)
           INSERT INTO runtime_policy_versions(company_id,version,title,policy,evidence,activated_by,is_active)
           SELECT company_id,'memory-on','Memory on','{"memory_injection_enabled":true}'::jsonb,'{}'::jsonb,'test',true FROM retired"#,
    )
    .bind(policy_id)
    .execute(&pool)
    .await
    .unwrap();
    let enabled = build_worker_context_prefix(&pool, &task, "worker").await;
    assert!(enabled.contains("runtime-memory-secret"));
}

async fn seed_worker_skill(
    pool: &PgPool,
    company_id: Uuid,
    slug: &str,
    lifecycle: &str,
    trust_state: &str,
    enabled: bool,
    permissions: Value,
) {
    sqlx::query(
        r#"INSERT INTO company_skills
             (company_id,slug,name,description,body,skill_path,source,
              metadata,permissions,required_tools,expected_artifacts,eval_fixtures,
              governance_class,lifecycle,promotion_evidence,content_sha256)
           VALUES
             ($1,$2,$2,'test skill','skill body','skills/test/SKILL.md','test',
              jsonb_build_object('trust_state',$3,'enabled',$4),$5::jsonb,
              ARRAY['company_update_task']::text[],'[{"kind":"report","required":true}]'::jsonb,
              '[{"fixture_id":"fixture","prompt":"test","acceptance":{}}]'::jsonb,
              'read_only',$6,
              CASE WHEN $6='promoted' THEN '{"reviewer":"test"}'::jsonb ELSE 'null'::jsonb END,
              CASE WHEN $6='promoted' THEN repeat('a',64) ELSE '' END)"#,
    )
    .bind(company_id)
    .bind(slug)
    .bind(trust_state)
    .bind(enabled)
    .bind(sqlx::types::Json(permissions))
    .bind(lifecycle)
    .execute(pool)
    .await
    .expect("seed worker skill");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn worker_skill_prompt_requires_promoted_trusted_enabled_row(pool: PgPool) {
    let (company_id, _task_id) = seed_native_receipt_task(&pool, "worker-skill-eligibility").await;
    assert!(
        super::build_worker_skill_instruction_block(&pool, company_id, "operator-chat", None,)
            .await
            .expect("operator-chat compatibility path")
            .is_empty()
    );
    let permissions = json!([{"permission":"company_os:tasks","required":true}]);
    for (slug, lifecycle, trust_state, enabled) in [
        ("candidate-skill", "candidate", "trusted", true),
        ("reviewed-skill", "promoted", "reviewed", true),
        ("disabled-skill", "promoted", "trusted", false),
        ("quarantined-skill", "promoted", "quarantined", false),
    ] {
        seed_worker_skill(
            &pool,
            company_id,
            slug,
            lifecycle,
            trust_state,
            enabled,
            permissions.clone(),
        )
        .await;
        let refused = super::build_worker_skill_instruction_block(&pool, company_id, slug, None)
            .await
            .expect_err("ineligible skill must not become prompt instructions");
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1["code"], "worker_skill_not_eligible");
    }

    seed_worker_skill(
        &pool,
        company_id,
        "eligible-skill",
        "promoted",
        "trusted",
        true,
        permissions,
    )
    .await;
    let context = VerifiedTurnContext {
        principal: crate::harness::PrincipalRef::verified(
            "eligible-principal",
            Some("token-ref"),
            ["company_os:tasks"],
            None::<String>,
        ),
        enforce_scopes: false,
        governance: json!({}),
    };
    let prompt = super::build_worker_skill_instruction_block(
        &pool,
        company_id,
        "eligible-skill",
        Some(&context),
    )
    .await
    .expect("eligible skill should render");
    assert!(prompt.contains("skill body"));
    assert!(prompt.contains("promoted HSM Company Skill"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn worker_skill_prompt_enforces_required_permission_authority(pool: PgPool) {
    let (company_id, _task_id) = seed_native_receipt_task(&pool, "worker-skill-permissions").await;
    seed_worker_skill(
        &pool,
        company_id,
        "tasks-skill",
        "promoted",
        "trusted",
        true,
        json!([{"permission":"company_os:tasks","required":true}]),
    )
    .await;
    let context = VerifiedTurnContext {
        principal: crate::harness::PrincipalRef::verified(
            "limited-principal",
            Some("token-ref"),
            ["company_os:memory"],
            None::<String>,
        ),
        enforce_scopes: true,
        governance: json!({}),
    };
    let refused = super::build_worker_skill_instruction_block(
        &pool,
        company_id,
        "tasks-skill",
        Some(&context),
    )
    .await
    .expect_err("missing required skill permission must refuse");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["code"], "worker_skill_permission_denied");

    let refused =
        super::build_worker_skill_instruction_block(&pool, company_id, "tasks-skill", None)
            .await
            .expect_err("required permission must refuse without verified context");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["code"], "worker_skill_permission_denied");

    let unenforced_context = VerifiedTurnContext {
        enforce_scopes: false,
        ..context.clone()
    };
    let refused = super::build_worker_skill_instruction_block(
        &pool,
        company_id,
        "tasks-skill",
        Some(&unenforced_context),
    )
    .await
    .expect_err("declared required permission must not bypass a disabled toggle");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["code"], "worker_skill_permission_denied");

    seed_worker_skill(
        &pool,
        company_id,
        "unsupported-skill",
        "promoted",
        "trusted",
        true,
        json!([{"permission":"vendor:secret","required":true}]),
    )
    .await;
    let refused =
        super::build_worker_skill_instruction_block(&pool, company_id, "unsupported-skill", None)
            .await
            .expect_err("unsupported required permission must refuse");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["code"], "worker_skill_permission_unsupported");

    seed_worker_skill(
        &pool,
        company_id,
        "unsupported-tool-skill",
        "promoted",
        "trusted",
        true,
        json!([{"permission":"company_os:tasks","required":false}]),
    )
    .await;
    sqlx::query(
        "UPDATE company_skills SET required_tools=ARRAY['legacy_read_alias']::text[] WHERE company_id=$1 AND slug='unsupported-tool-skill'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed unsupported required tool");
    let refused = super::build_worker_skill_instruction_block(
        &pool,
        company_id,
        "unsupported-tool-skill",
        None,
    )
    .await
    .expect_err("unsupported required tool must refuse prompt rendering");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1["code"], "worker_skill_tool_unsupported");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn ineligible_worker_skill_dispatch_is_refused_and_receipted(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "worker-skill-dispatch-refusal").await;
    seed_human_owner(&pool, company_id).await;
    seed_worker_skill(
        &pool,
        company_id,
        "candidate-skill",
        "candidate",
        "trusted",
        true,
        json!([]),
    )
    .await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("worker-test".to_string()),
            skill_slug: Some("candidate-skill".to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .expect_err("candidate skill must be refused before dispatch");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "worker_skill_not_eligible");

    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events
          WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'
          ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("skill refusal receipt");
    assert_eq!(payload["reason"], "worker_skill_not_eligible");
    assert_eq!(payload["http_status"], 409);
}

struct RecoveredJournalTool {
    executions: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for RecoveredJournalTool {
    fn name(&self) -> &str {
        "recovered_journal_tool"
    }

    fn description(&self) -> &str {
        "test tool that must not execute after private result replay"
    }

    fn parameters_schema(&self) -> Value {
        json!({"type":"object","additionalProperties":false})
    }

    fn annotations(&self) -> crate::tools::ToolAnnotations {
        crate::tools::ToolAnnotations {
            safety: Some("safe".to_string()),
            effect: Some("read_only".to_string()),
            permissions: vec!["filesystem:read".to_string()],
            approval: Some("none".to_string()),
            compaction: None,
        }
    }

    async fn execute(&self, _params: Value) -> ToolOutput {
        self.executions.fetch_add(1, Ordering::SeqCst);
        ToolOutput::success("unexpected execution")
    }
}

/// Seed the active human owner a company needs before its model-driven work
/// can dispatch (agent auto-suspension refuses `oversight_vacant` otherwise).
/// Named `owner` so later `bootstrap_owner_principal` calls recognise it.
pub(super) async fn seed_human_owner(pool: &PgPool, company_id: Uuid) {
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed human owner");
}

pub(super) async fn seed_native_receipt_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed native receipt company");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,2,100)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Receipt task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed native receipt task");
    (company_id, task_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_company_without_an_admission_policy_is_told_so(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-no-policy").await;
    sqlx::query("DELETE FROM company_autonomy_policies WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("remove the policy");
    let error = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect_err("no policy means no run");
    let (status, body) =
        capacity_admission_http_error(&error).expect("the refusal reaches the caller");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "capacity_policy_missing");
}

#[test]
fn a_build_without_local_models_says_so_instead_of_looking_like_an_outage() {
    assert!(llm_unavailable_gate(Some("ollama"), false).contains("--features ollama-provider"));
    assert!(llm_unavailable_gate(Some("ollama"), true).contains("LLM unavailable"));
    assert!(llm_unavailable_gate(Some("openrouter"), false).contains("LLM unavailable"));
}

#[tokio::test]
async fn only_a_blocked_finalize_call_reports_blocked_work() {
    let started = |tool: &str, input: Value| {
        finalizer_reports_blocked(
            &crate::runtime_control::CompletionEvent::tool_start_with_input(
                tool,
                "call",
                input,
                String::new(),
            ),
        )
    };
    assert_eq!(
        started("finalize_response", json!({"outcome":"blocked"})),
        Some(true)
    );
    assert_eq!(
        started("finalize_response", json!({"outcome":"completed"})),
        Some(false)
    );
    assert_eq!(
        started("finalize_response", json!({"message":"x"})),
        Some(false)
    );
    assert_eq!(started("read", json!({"outcome":"blocked"})), None);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn blocked_work_goes_to_a_person_and_is_never_done(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-blocked-work").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    // A repeated settlement must be recognised as the same one.
    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::blocked("hsm_native_worker", Some("the invoice file is missing")),
        )
        .await
        .expect("settle blocked work");
    }
    let (run, summary, state, requires_human, reason): (
        String,
        Option<String>,
        String,
        bool,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT run.status, run.summary, task.state, task.requires_human, task.status_reason \
         FROM agent_runs run JOIN tasks task ON task.id=run.task_id WHERE run.id=$1",
    )
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("read the settled run");
    assert_eq!(run, "waiting");
    assert_eq!(summary.as_deref(), Some("the invoice file is missing"));
    assert!(
        !matches!(state.as_str(), "done" | "close_pending"),
        "{state}"
    );
    assert!(requires_human, "a person must see it in their inbox");
    assert_eq!(
        reason.as_deref(),
        Some(" | human_queue:the invoice file is missing"),
        "the agent's reason is recorded once"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_dispatch_records_one_cross_domain_governed_admission(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-governed-execution-admission").await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) \
         VALUES($1,'worker-test','operator','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed accountable agent");
    sqlx::query("UPDATE tasks SET owner_persona='worker-test' WHERE id=$1 AND company_id=$2")
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("assign accountable agent");

    begin_native_worker_dispatch_for_test(&pool, task_id, company_id, "worker-test")
        .await
        .expect("start governed native execution");

    let evidence: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT evidence FROM company_governed_execution_admissions \
         WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load cross-domain admission receipt");

    assert_eq!(
        evidence.0["schema"],
        "hsm.company_os.governed_execution_admission.v1"
    );
    assert_eq!(evidence.0["tenant"]["company_id"], json!(company_id));
    assert_eq!(evidence.0["tenant"]["task_id"], json!(task_id));
    assert_eq!(evidence.0["work_state"]["projection"], "in_sync");
    assert_eq!(
        evidence.0["accountability"]["company_agent_id"],
        json!(agent_id)
    );
    let run_agent_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT company_agent_id FROM agent_runs WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load run accountability binding");
    assert_eq!(run_agent_id, Some(agent_id));
    assert_eq!(evidence.0["human_gate"]["status"], "cleared");
    assert_eq!(evidence.0["budget"]["status"], "enforced");
    assert_eq!(evidence.0["provenance"]["status"], "recorded");
    assert!(matches!(
        evidence.0["memory"]["status"].as_str(),
        Some("bound" | "explicitly_omitted")
    ));
    assert_eq!(
        evidence.0["memory"]["injection_evidence"]["schema"],
        super::super::memory_arbitrator::WORKER_MEMORY_INJECTION_SCHEMA
    );
    assert!(matches!(
        evidence.0["enterprise_context"]["status"].as_str(),
        Some("bound" | "explicitly_omitted")
    ));
    assert_eq!(evidence.0["economics"]["status"], "stream_bound");
}

fn test_native_host_model_binding() -> Value {
    json!({
        "schema": super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1,
        "provider": "ollama",
        "model": "qwen2.5:1.5b",
        "effective_model": "qwen2.5:1.5b",
        "source": super::super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK,
        "attestation": {
            "authority": "company_os",
            "reference": "company_active_model:qwen2.5:1.5b"
        },
        "fallback_policy": "company_adopted",
        "fallback_reason": "test unattended fallback",
        "requested_model": null
    })
}

async fn seed_linked_native_terminal_run(
    pool: &PgPool,
    slug: &str,
) -> (Uuid, Uuid, NativeWorkerDispatchIdentity) {
    let (company_id, task_id) = seed_native_receipt_task(pool, slug).await;
    super::super::bead_correlation::link_bead_to_task(
        pool,
        company_id,
        &format!("{slug}-bead"),
        task_id,
        "native_terminal_test",
        "worker-test",
    )
    .await
    .expect("link native terminal task");
    sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='worker-test',checked_out_until=now()+interval '1 hour' WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(pool)
        .await
        .expect("activate linked native task");
    let identity = NativeWorkerDispatchIdentity::new();
    sqlx::query(
        r#"INSERT INTO agent_runs(
                   id,company_id,task_id,external_system,status,meta,
                   native_session_id,worker_lease_generation,
                   worker_lease_expires_at,worker_lease_heartbeat_at
               ) VALUES(
                   $1,$2,$3,'hsm','running',jsonb_build_object(
                       'dispatch_generation',$4::text,
                       'host_model_binding',$5::jsonb
                   ),
                   'native-linked-test-session',$4,NOW()+interval '5 minutes',NOW()
               )"#,
    )
    .bind(identity.run_id)
    .bind(company_id)
    .bind(task_id)
    .bind(identity.dispatch_generation)
    .bind(SqlxJson(test_native_host_model_binding()))
    .execute(pool)
    .await
    .expect("seed linked native run");
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,dispatch_generation,run_status
           ) VALUES($1,$2,$3,$4,'running')"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(identity.run_id)
    .bind(identity.dispatch_generation)
    .execute(pool)
    .await
    .expect("seed linked native snapshot");
    (company_id, task_id, identity)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn channel_principal_comes_from_active_canonical_assignment(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "channel-principal-canonical-assignment").await;
    sqlx::query(
        r#"INSERT INTO company_agents(company_id,name,role,status)
               VALUES ($1,'canonical-worker','worker','active'),
                      ($1,'request-actor','worker','active')"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed active agents");
    sqlx::query(
            "UPDATE tasks SET state='in_progress', checked_out_by='canonical-worker', owner_persona='request-actor' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("assign task");

    let resolved = resolve_admitted_channel_principal(&pool, company_id, task_id)
        .await
        .expect("resolve assignment");
    assert_eq!(
        resolved.as_ref().map(|principal| principal.as_str()),
        Some("canonical-worker")
    );

    sqlx::query("UPDATE company_agents SET status='inactive' WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("deactivate roster");
    let inactive = resolve_admitted_channel_principal(&pool, company_id, task_id)
        .await
        .expect("resolve inactive assignment");
    assert!(
        inactive.is_none(),
        "inactive assignments cannot mint channel identity"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn execute_worker_refuses_uuid_shaped_name_conflict_before_spend_persistence(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "execute-worker-uuid-name-conflict").await;
    seed_human_owner(&pool, company_id).await;
    let id_interpretation: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed UUID identity");
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .execute(&pool)
        .await
        .expect("seed UUID-shaped name identity");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some(id_interpretation.to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "active_agent_identity_required");
    let persisted: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM spend_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count persisted spend");
    assert_eq!(
        persisted, 0,
        "ambiguous actor cannot charge either identity"
    );
    let runs: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agent_runs WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count worker runs");
    assert_eq!(runs, 0, "ambiguous actor cannot create a worker run");
}

#[test]
fn llm_unavailable_reply_is_terminal_error_signal() {
    assert!(worker_reply_is_llm_unavailable(
        "LLM unavailable for agentic execution after 1 attempt(s) on turn 0"
    ));
    assert!(worker_reply_is_llm_unavailable(
        "Ollama returned status 404 while loading model"
    ));
    assert!(!worker_reply_is_llm_unavailable(
        "Worker completed with PASS and cited bash evidence"
    ));
}

#[test]
fn native_worker_required_receipt_start_sql_has_exact_task_and_generation_guard() {
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("company_id=$2"));
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("state IN ('open','in_progress')"));
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("RETURNING id"));
    assert!(NATIVE_WORKER_START_INSERT_SQL.contains("WHERE id=$2 AND company_id=$3"));
    assert!(NATIVE_WORKER_START_INSERT_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_START_INSERT_SQL.contains("company_agent_id"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("task_id=$2"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("company_id=$3"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("status='running'"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("dispatch_generation"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("id=$1"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("task_id=$2"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("company_id=$3"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("status='running'"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("dispatch_generation"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("FOR UPDATE"));
}

#[tokio::test]
async fn native_worker_required_receipt_monitor_returns_first_persistence_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
    let (_stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_writer = Arc::clone(&attempts);
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "receipt-test".to_string(),
        move |_event| {
            attempts_for_writer.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>("forced live receipt failure".to_string()) }
        },
    );

    events_tx
        .send({
            let mut event = crate::runtime_control::CompletionEvent::tool_start(
                "bash",
                "receipt-failure",
                "starting".to_string(),
            );
            event.task_key = Some("receipt-test".to_string());
            event
        })
        .expect("monitor must be subscribed");

    let err = handle
        .await
        .expect("owned monitor must not panic")
        .expect_err("required persistence failure must reach the owner");
    assert!(err.contains("forced live receipt failure"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn native_receipt_monitor_persists_tool_complete_before_owner_stops() {
    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let observed = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let observed_for_writer = observed.clone();
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "receipt-complete".to_string(),
        move |event| {
            let observed = observed_for_writer.clone();
            async move {
                observed.lock().await.push(event.event_type);
                Ok::<(), String>(())
            }
        },
    );

    let mut event = crate::runtime_control::CompletionEvent::tool_completion(
        "bash",
        "complete-call",
        true,
        "completed".to_string(),
    );
    event.task_key = Some("receipt-complete".to_string());
    events_tx.send(event).expect("monitor must be subscribed");

    let persisted = stop_native_receipt_monitor_with_timeout(
        stop_tx,
        handle,
        std::time::Duration::from_millis(200),
    )
    .await
    .expect("owner synchronization must persist tool completion");
    assert_eq!(persisted, 1);
    assert_eq!(observed.lock().await.as_slice(), ["tool_complete"]);
}

#[tokio::test]
async fn native_receipt_monitor_propagates_tool_error_persistence_failure_to_owner() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
    let (_stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_writer = Arc::clone(&attempts);
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "receipt-error".to_string(),
        move |_event| {
            attempts_for_writer.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>("forced tool error receipt failure".to_string()) }
        },
    );

    let mut event = crate::runtime_control::CompletionEvent::tool_error(
        "bash",
        "error-call",
        "failed".to_string(),
    );
    event.task_key = Some("receipt-error".to_string());
    events_tx.send(event).expect("monitor must be subscribed");

    let err = tokio::time::timeout(std::time::Duration::from_millis(200), handle)
        .await
        .expect("live monitor must process tool error")
        .expect("owned monitor must not panic")
        .expect_err("tool error persistence failure must reach the owner");
    assert!(err.contains("forced tool error receipt failure"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn native_receipt_tool_call_counter_excludes_tool_outcomes() {
    assert!(native_receipt_counts_as_tool_call("tool_start"));
    assert!(!native_receipt_counts_as_tool_call("tool_start_delta"));
    assert!(!native_receipt_counts_as_tool_call("tool_complete"));
    assert!(!native_receipt_counts_as_tool_call("tool_error"));
}

#[test]
fn terminal_human_gate_recheck_converts_success_to_waiting() {
    let terminal = NativeWorkerTerminal::success(
        "hsm_native_worker",
        Some("approval requested"),
        Some("must not complete"),
        true,
    );
    let gated = native_terminal_after_governance_recheck(terminal, true);
    assert_eq!(gated.status, "waiting");
    assert!(!gated.complete_task);
    assert!(gated.completion_note.is_none());
}

#[tokio::test]
async fn native_receipt_monitor_accepts_only_exact_dispatch_correlation() {
    let (events_tx, events_rx) = tokio::sync::broadcast::channel(16);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let observed = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let observed_for_writer = observed.clone();
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "run-a:generation-a".to_string(),
        move |event| {
            let observed = observed_for_writer.clone();
            async move {
                observed
                    .lock()
                    .await
                    .push(event.call_id.unwrap_or_default());
                Ok::<(), String>(())
            }
        },
    );

    for (key, call_id) in [
        (Some("run-a:generation-a"), "owned"),
        (Some("run-b:generation-b"), "other"),
        (None, "unscoped"),
    ] {
        let mut event = crate::runtime_control::CompletionEvent::tool_start(
            "bash",
            call_id,
            "starting".to_string(),
        );
        event.task_key = key.map(ToOwned::to_owned);
        events_tx.send(event).expect("monitor is subscribed");
    }

    let persisted = stop_native_receipt_monitor_with_timeout(
        stop_tx,
        handle,
        std::time::Duration::from_millis(200),
    )
    .await
    .expect("exact monitor drain must finish");
    assert_eq!(persisted, 1);
    assert_eq!(observed.lock().await.as_slice(), ["owned"]);
}

#[tokio::test]
async fn native_receipt_monitor_stop_is_bounded_under_continuous_unrelated_traffic() {
    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4096);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "owned-run:generation".to_string(),
        |_event| async { Ok::<(), String>(()) },
    );
    let traffic = tokio::spawn(async move {
        loop {
            let mut event = crate::runtime_control::CompletionEvent::tool_start(
                "bash",
                "other",
                "starting".to_string(),
            );
            event.task_key = Some("other-run:generation".to_string());
            if events_tx.send(event).is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
    });
    tokio::task::yield_now().await;

    let persisted = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        stop_native_receipt_monitor_with_timeout(
            stop_tx,
            handle,
            std::time::Duration::from_millis(100),
        ),
    )
    .await
    .expect("owner stop must have a hard deadline")
    .expect("unrelated traffic is not an owner failure");
    traffic.abort();
    assert_eq!(persisted, 0);
}

#[test]
fn native_dispatch_admission_sql_locks_task_before_active_run_lookup() {
    assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("company_id=$2"));
    assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("FOR UPDATE"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("task_id=$1"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("company_id=$2"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("external_system='hsm'"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("status='running'"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("native_session_id"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("worker_lease_generation"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("worker_lease_expires_at"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("ORDER BY started_at DESC, id DESC"));
    assert!(NATIVE_WORKER_RECLAIM_SQL.contains("worker_lease_expires_at <= NOW()"));
    assert!(NATIVE_WORKER_RECLAIM_SQL.contains("worker_lease_generation=$5"));
}

#[test]
fn native_success_task_mutation_requires_current_in_progress_state() {
    assert!(NATIVE_WORKER_SUCCESS_TASK_SQL.contains("state='in_progress'"));
    assert!(!NATIVE_WORKER_SUCCESS_TASK_SQL.contains("state IN ('in_progress','done')"));
}

#[test]
fn native_terminal_task_mutation_atomically_releases_only_its_actor_checkout() {
    for sql in [NATIVE_WORKER_SUCCESS_TASK_SQL, NATIVE_WORKER_ERROR_TASK_SQL] {
        assert!(sql.contains("checked_out_by=CASE"));
        assert!(sql.contains("COALESCE(checked_out_by=$"));
        assert!(sql.contains(", FALSE) AS release_checkout"));
        assert!(sql.contains("checked_out_until=CASE"));
    }
}

#[test]
fn native_worker_has_no_post_settlement_checkout_release() {
    let source = include_str!("../http_worker.rs");
    let production = source
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("worker production source");
    assert!(!production.contains("release_task_for_dispatch("));
    assert!(!production.contains("http_tasks::release_task("));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_starts_native_worker_after_applied_external_claim(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-runtime-applied-claim").await;
    let bead_id = "bead-native-runtime-applied-claim";
    super::super::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "native_runtime_test",
        "worker-test",
    )
    .await
    .unwrap();
    let (operation, _) = super::super::bead_outbox::prepare(
        &pool,
        super::super::bead_outbox::PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: super::super::bead_outbox::Operation::Claim,
            idempotency_key: "native-runtime-applied-claim",
            actor: "worker-test",
        },
    )
    .await
    .unwrap();
    super::super::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation.id,
        "native-runtime-applied-claim-execution",
        "test-executor",
        "v1",
    )
    .await
    .unwrap();
    super::super::bead_outbox::settle_execution(
        &pool,
        company_id,
        operation.id,
        super::super::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();
    let runtime_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();

    begin_native_worker_dispatch_for_test(&runtime_pool, task_id, company_id, "worker-test")
        .await
        .expect("runtime role starts native execution after the applied claim");

    let persisted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 \
         AND external_system='hsm' AND status='running'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(persisted, 1);
}

#[test]
fn native_terminal_settlement_locks_task_before_run_and_receipt() {
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("FOR UPDATE OF task"));
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("task.id=$1"));
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("task.company_id=$2"));
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("phase='linked'"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("FOR UPDATE"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("task_id=$2"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("company_id=$3"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_generation=$4::uuid"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("status <> 'running'"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_expires_at > NOW()"));
    assert!(!NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("status='running'"));

    let source = include_str!("../http_worker.rs");
    let settlement = source
        .split("async fn settle_native_worker_run")
        .nth(1)
        .and_then(|tail| tail.split("fn spawn_native_receipt_monitor_with").next())
        .expect("native settlement source");
    let task_lock = settlement
        .find("NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL")
        .expect("task lock call");
    let run_lock = settlement
        .find("NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL")
        .expect("run lock call");
    let receipt = settlement
        .find("execution_log::append_tx")
        .expect("receipt append call");
    assert!(
        task_lock < run_lock && run_lock < receipt,
        "task lock must precede run lock and terminal receipt"
    );
}

#[test]
fn every_non_success_terminal_receipt_carries_a_reason() {
    // hsm-6j5k: the worker failed, the ledger recorded `status: "error"`, and no
    // reader could tell why. Six investigation runs and two retracted root causes
    // came out of that silence. A non-success terminal must always answer "why".
    let named =
        NativeWorkerTerminal::error("hsm_native_worker", Some("every mutating tool was refused"));
    let (summary, reason) = native_terminal_receipt_reason(&named);
    assert_eq!(summary, Some("every mutating tool was refused"));
    assert_eq!(reason, Some("every mutating tool was refused"));

    // No reason supplied is a defect in the failing path, so it is named rather
    // than left blank -- an operator can grep the marker and find the gap.
    let unnamed = NativeWorkerTerminal::error("hsm_native_worker", None);
    let (summary, reason) = native_terminal_receipt_reason(&unnamed);
    assert_eq!(summary, None);
    assert_eq!(reason, Some(NATIVE_TERMINAL_REASON_UNSPECIFIED));

    // Whitespace is not a reason.
    let blank = NativeWorkerTerminal::error("hsm_native_worker", Some("   \n  "));
    let (summary, reason) = native_terminal_receipt_reason(&blank);
    assert_eq!(summary, None);
    assert_eq!(reason, Some(NATIVE_TERMINAL_REASON_UNSPECIFIED));

    // Every non-success status carries the guarantee, not just `error`.
    for terminal in [
        NativeWorkerTerminal::waiting("hsm_native_worker", None),
        NativeWorkerTerminal::cancelled("hsm_native_worker", None),
    ] {
        let status = terminal.status;
        assert_eq!(
            native_terminal_receipt_reason(&terminal).1,
            Some(NATIVE_TERMINAL_REASON_UNSPECIFIED),
            "non-success terminal {status} must carry a reason"
        );
    }

    // Success carries its summary and no reason: there is nothing to explain.
    let ok = NativeWorkerTerminal::success("hsm_native_worker", Some("done"), Some("done"), true);
    let (summary, reason) = native_terminal_receipt_reason(&ok);
    assert_eq!(summary, Some("done"));
    assert_eq!(reason, None);
}

#[test]
fn native_terminal_receipt_persists_the_reason_and_failures_do_not_report_the_agent_reply() {
    let source = include_str!("../http_worker.rs");
    let settlement = source
        .split("async fn settle_native_worker_run")
        .nth(1)
        .and_then(|tail| tail.split("fn spawn_native_receipt_monitor_with").next())
        .expect("native settlement source");
    // The rule is worthless if the receipt does not actually carry the fields.
    assert!(
        settlement.contains("\"summary\": terminal_summary,"),
        "terminal receipt must persist the summary"
    );
    assert!(
        settlement.contains("\"reason\": terminal_reason,"),
        "terminal receipt must persist the failure reason"
    );

    // On failure the agent's last reply is not the cause -- in the hsm-6j5k runs
    // it was a cheerful finalize_response while every mutating tool was refused.
    // The captured cause must win, so a future refactor cannot quietly go back
    // to reporting whatever the model happened to say last.
    assert!(
        source.contains("let failure_summary = failure_reason"),
        "the failing terminal must prefer the captured failure reason over the agent reply"
    );
}

#[test]
fn native_terminal_fingerprint_covers_every_terminal_mutation_field() {
    let baseline = NativeWorkerTerminal::success(
        "hsm_native_worker",
        Some("summary"),
        Some("completion note"),
        true,
    );
    let baseline_fingerprint = native_terminal_fingerprint(&baseline);
    let variants = [
        NativeWorkerTerminal::success(
            "different_backend",
            Some("summary"),
            Some("completion note"),
            true,
        ),
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("different summary"),
            Some("completion note"),
            true,
        ),
        NativeWorkerTerminal::success("hsm_native_worker", Some("summary"), None, true),
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("summary"),
            Some("completion note"),
            false,
        ),
        NativeWorkerTerminal::error("hsm_native_worker", Some("summary")),
    ];

    assert!(variants
        .iter()
        .all(|variant| native_terminal_fingerprint(variant) != baseline_fingerprint));
}

#[test]
fn native_admission_binds_snapshot_to_run_and_dispatch_generation() {
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("run_id"));
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("run_id=EXCLUDED.run_id"));
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL
        .contains("dispatch_generation=EXCLUDED.dispatch_generation"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn analytical_binding_failure_cannot_block_live_native_dispatch(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-lineage-binding-fault").await;
    let bead_id = "bead-native-lineage-binding-fault";
    super::super::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "native_lineage_test",
        "worker-test",
    )
    .await
    .unwrap();
    let (operation, _) = super::super::bead_outbox::prepare(
        &pool,
        super::super::bead_outbox::PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: super::super::bead_outbox::Operation::Claim,
            idempotency_key: "native-lineage-binding-claim",
            actor: "worker-test",
        },
    )
    .await
    .unwrap();
    super::super::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation.id,
        "native-lineage-binding-execution",
        "test-executor",
        "v1",
    )
    .await
    .unwrap();
    super::super::bead_outbox::settle_execution(
        &pool,
        company_id,
        operation.id,
        super::super::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        r#"CREATE OR REPLACE FUNCTION company_flywheel_bind_authoritative_run(
               p_company_id UUID,p_task_id UUID,p_run_id UUID,p_claim_operation_id UUID
           ) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
           SET search_path=pg_catalog,public AS $$
           BEGIN RAISE EXCEPTION 'injected analytical binding failure'; END $$"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    begin_native_worker_dispatch_for_test(&pool, task_id, company_id, "worker-test")
        .await
        .expect("analytical failure is isolated from native dispatch");
    let persisted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 \
         AND external_system='hsm' AND status='running'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(persisted, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_worker_required_receipt_start_failure_rolls_back_run(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-receipt-start-rollback").await;
    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_native_execution_start() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_start' THEN
                       RAISE EXCEPTION 'forced execution_start receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_native_execution_start_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_native_execution_start()"#,
    )
    .execute(&pool)
    .await
    .expect("install failing start receipt trigger");
    let identity = NativeWorkerDispatchIdentity::new();

    let result = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;

    assert!(result.is_err(), "start receipt failure must propagate");
    let run_count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE id=$1")
        .bind(identity.run_id)
        .fetch_one(&pool)
        .await
        .expect("count rolled back run");
    assert_eq!(
        run_count, 0,
        "run insert must roll back with its start receipt"
    );
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled back task state");
    assert_eq!(
        task_state, "open",
        "task claim must roll back with its receipt"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_worker_fresh_start_refuses_human_or_dependency_blocked_work(pool: PgPool) {
    let (company_id, human_task) = seed_native_receipt_task(&pool, "native-admission-human").await;
    sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
        .bind(human_task)
        .execute(&pool)
        .await
        .unwrap();
    let human_identity = NativeWorkerDispatchIdentity::new();
    let human = begin_native_worker_dispatch(
        &pool,
        human_task,
        company_id,
        human_identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;
    assert!(human.is_err());

    let (dependency_company, blocked_task) =
        seed_native_receipt_task(&pool, "native-admission-dependency").await;
    let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'unfinished','open',2) RETURNING id",
        )
        .bind(dependency_company)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(dependency_company)
        .bind(blocked_task)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
    let blocked_identity = NativeWorkerDispatchIdentity::new();
    let blocked = begin_native_worker_dispatch(
        &pool,
        blocked_task,
        dependency_company,
        blocked_identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;
    assert!(blocked.is_err());

    for (task_id, run_id) in [
        (human_task, human_identity.run_id),
        (blocked_task, blocked_identity.run_id),
    ] {
        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "open");
        assert_eq!(runs, 0);
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_worker_admission_categorically_excludes_recovery_proposals(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-admission-recovery-proposal").await;
    sqlx::query(
        r#"UPDATE tasks
              SET requires_human=false,
                  capability_refs='[{"kind":"replanner","ref":"replan_proposal"}]'::jsonb
            WHERE id=$1 AND company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("release synthetic recovery proposal");
    let identity = NativeWorkerDispatchIdentity::new();

    let admission = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "auto-worker",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;

    assert!(
        matches!(admission, Err(sqlx::Error::RowNotFound)),
        "recovery proposal must be invisible to native worker admission: {admission:?}"
    );
    let projection: (String, i64) = sqlx::query_as(
        r#"SELECT task.state,
                  (SELECT count(*) FROM agent_runs run
                    WHERE run.company_id=task.company_id
                      AND run.task_id=task.id
                      AND run.external_system='hsm')
             FROM tasks task
            WHERE task.id=$1 AND task.company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read refused recovery proposal projection");
    assert_eq!(projection, ("open".into(), 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_dispatch_supersedes_auto_dispatch_under_the_task_fence(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-supersedes-auto-dispatch").await;
    let auto_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed in-flight auto-dispatch run");
    sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("make auto-dispatch task active");

    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("direct worker must take authority from auto-dispatch");

    let (auto_status, auto_meta): (String, SqlxJson<Value>) =
        sqlx::query_as("SELECT status,meta FROM agent_runs WHERE id=$1")
            .bind(auto_run_id)
            .fetch_one(&pool)
            .await
            .expect("load superseded auto-dispatch");
    assert_eq!(auto_status, "cancelled");
    assert_eq!(
        auto_meta.0["superseded_by_native_worker"]["run_id"],
        json!(identity.run_id.to_string())
    );
    let receipt: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT payload FROM task_events
               WHERE task_id=$1 AND event_type='execution_start'
               ORDER BY seq DESC LIMIT 1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load native start receipt");
    assert_eq!(
        receipt.0["superseded_auto_dispatch_runs"],
        json!([auto_run_id])
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_worker_required_receipt_wrong_company_propagates(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-receipt-company-owner").await;
    let wrong_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('native-receipt-company-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed wrong company");
    let event = crate::runtime_control::CompletionEvent::tool_start(
        "bash",
        "wrong-company",
        "starting".to_string(),
    );

    let result =
        persist_native_live_receipt(&pool, task_id, wrong_company_id, "worker-test", event).await;

    assert!(result.is_err(), "wrong-company receipt must not disappear");
    let event_count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count task events");
    assert_eq!(event_count, 0);
    let owner_count: i64 = sqlx::query_scalar("SELECT count(*) FROM companies WHERE id=$1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner company remains");
    assert_eq!(owner_count, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_worker_required_receipt_terminal_failure_rolls_back_success(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-receipt-terminal-rollback").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_native_execution_complete() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_complete' THEN
                       RAISE EXCEPTION 'forced execution_complete receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_native_execution_complete_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_native_execution_complete()"#,
    )
    .execute(&pool)
    .await
    .expect("install failing terminal receipt trigger");

    let result = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("complete summary"),
            Some("completion note"),
            true,
        ),
    )
    .await;

    assert!(result.is_err(), "terminal receipt failure must propagate");
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(identity.run_id)
        .fetch_one(&pool)
        .await
        .expect("load run status");
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task state");
    assert_eq!(run_status, "running");
    assert_eq!(
        task_state, "in_progress",
        "failed terminal transaction must preserve its pre-settlement task state"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_terminal_settlement_releases_matching_checkout_with_audit(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-checkout-release").await;
    sqlx::query(
            "UPDATE tasks SET checked_out_by='worker-test', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed owned checkout");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");

    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("expected failure")),
    )
    .await
    .expect("settle and release checkout");

    let checkout: Option<String> =
        sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load checkout");
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='release_checkout' AND payload->>'via'='native_terminal_settlement'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count checkout release receipts");
    assert_eq!(checkout, None);
    assert_eq!(receipts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_terminal_settlement_preserves_reassigned_checkout(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-checkout-reassigned").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    sqlx::query(
            "UPDATE tasks SET checked_out_by='successor', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("reassign checkout");

    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("expected failure")),
    )
    .await
    .expect("settle without clearing successor");

    let checkout: Option<String> =
        sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load successor checkout");
    assert_eq!(checkout.as_deref(), Some("successor"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_checkout_release_audit_failure_rolls_back_terminal_settlement(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-checkout-audit-rollback").await;
    sqlx::query(
            "UPDATE tasks SET checked_out_by='worker-test', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed owned checkout");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_dispatch_checkout_release() RETURNS trigger AS $$
               BEGIN
                   IF NEW.action = 'release_checkout' THEN
                       RAISE EXCEPTION 'forced checkout release audit failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_dispatch_checkout_release_trg
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION reject_dispatch_checkout_release()"#,
    )
    .execute(&pool)
    .await
    .expect("install failing checkout receipt trigger");

    let result = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("expected failure")),
    )
    .await;

    assert!(result.is_err());
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(identity.run_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled back run");
    let task: (String, Option<String>) =
        sqlx::query_as("SELECT state, checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load rolled back task");
    assert_eq!(run_status, "running");
    assert_eq!(task.0, "in_progress");
    assert_eq!(task.1.as_deref(), Some("worker-test"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_exact_terminal_retry_is_idempotent(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-idempotent-retry").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");

    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success(
                "hsm_native_worker",
                Some("complete summary"),
                Some("completion note"),
                true,
            ),
        )
        .await
        .expect("exact terminal replay is successful");
    }

    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_complete' AND payload->>'run_id'=$2",
        )
        .bind(task_id)
        .bind(identity.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count native terminal receipts");
    let notes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks, jsonb_array_elements(context_notes) note WHERE tasks.id=$1 AND note->>'text'='completion note' AND note->>'actor'='worker-test'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count native completion notes");
    let terminal: (String, Option<Uuid>, i64) =
        sqlx::query_as("SELECT state,terminal_run_id,terminal_generation FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load unlinked native terminal state");
    let snapshot: (Uuid, Uuid, String, bool) = sqlx::query_as(
        "SELECT run_id,dispatch_generation,run_status,finished_at IS NOT NULL
           FROM task_run_snapshots WHERE task_id=$1 AND company_id=$2",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("load exact successful snapshot");
    let terminal_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_terminal_receipts
          WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND terminal_generation=$4",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(identity.run_id)
    .bind(terminal.2)
    .fetch_one(&pool)
    .await
    .expect("count immutable exact terminal receipts");
    assert_eq!(receipts, 1);
    assert_eq!(notes, 1);
    assert_eq!(terminal, ("done".to_owned(), Some(identity.run_id), 1));
    assert_eq!(
        snapshot,
        (
            identity.run_id,
            identity.dispatch_generation,
            "success".to_owned(),
            true
        )
    );
    assert_eq!(terminal_receipts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn linked_native_success_is_idempotently_staged_close_pending(pool: PgPool) {
    let (company_id, task_id, identity) =
        seed_linked_native_terminal_run(&pool, "native-linked-terminal-idempotent").await;
    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success(
                "hsm_native_worker",
                Some("linked complete summary"),
                Some("linked completion note"),
                true,
            ),
        )
        .await
        .expect("linked native terminal replay");
    }

    let (run_status, snapshot_status, task_state, checkout): (
        String,
        String,
        String,
        Option<String>,
    ) = sqlx::query_as(
        r#"SELECT run.status,snapshot.run_status,task.state,task.checked_out_by
                   FROM agent_runs run
                   JOIN tasks task ON task.id=run.task_id AND task.company_id=run.company_id
                   JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id AND snapshot.company_id=task.company_id
                   WHERE run.id=$1"#,
    )
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("load linked native settlement");
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_settlement_pending' AND payload->>'run_id'=$2 AND payload->>'status'='settlement_pending' AND payload->>'task_state'='close_pending' AND payload->>'external_close_required'='true'",
        )
        .bind(task_id)
        .bind(identity.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count linked native terminal receipts");
    let terminal_receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE task_id=$1 AND event_type='execution_settlement_pending' AND payload->>'run_id'=$2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .bind(identity.run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("load linked native terminal receipt");
    assert_eq!(terminal_receipt["provider"], "ollama");
    assert_eq!(terminal_receipt["effective_model"], "qwen2.5:1.5b");
    assert_eq!(
        terminal_receipt["receipt"]["host_model_binding"]["source"],
        super::super::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK
    );
    assert!(terminal_receipt["receipt"]["usage"].is_object());
    assert!(terminal_receipt["receipt"]["cost_usd"].is_null());
    let notes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks,jsonb_array_elements(context_notes) note WHERE tasks.id=$1 AND note->>'text'='linked completion note' AND note->>'actor'='worker-test'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count linked native completion notes");
    let completion_stamps: i64 = sqlx::query_scalar(
        r#"SELECT count(*)
               FROM bead_task_correlations correlation
               JOIN governance_events receipt
                 ON receipt.id=correlation.receipt_id
                AND receipt.company_id=correlation.company_id
               WHERE correlation.company_id=$1
                 AND correlation.task_id=$2
                 AND correlation.run_id=$3
                 AND correlation.phase='completed'
                 AND correlation.outcome='success'
                 AND receipt.action='authored_bead_completion'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("count linked native completion stamps");
    assert_eq!(run_status, "settlement_pending");
    assert_eq!(snapshot_status, "settlement_pending");
    assert_eq!(task_state, "close_pending");
    assert_eq!(checkout, None);
    assert_eq!(receipts, 1);
    assert_eq!(notes, 0);
    assert_eq!(completion_stamps, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn should_reject_terminal_replay_with_mismatched_content(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-mismatch-retry").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("first error")),
    )
    .await
    .expect("settle first terminal");

    let replay = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("different error")),
    )
    .await;
    assert!(replay.is_err());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn should_settle_cancelled_worker_exactly_once(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-cancelled-terminal-idempotent").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");

    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::cancelled("hsm_native_worker", Some("cancelled by operator")),
        )
        .await
        .expect("cancelled terminal replay is idempotent");
    }

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_complete' AND payload->>'run_id'=$2",
    )
    .bind(task_id)
    .bind(identity.run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("count cancelled terminal receipts");
    let (run_status, task_state): (String, String) = sqlx::query_as(
        "SELECT run.status, task.state FROM agent_runs run JOIN tasks task ON task.id=run.task_id WHERE run.id=$1",
    )
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("load cancelled terminal state");
    assert_eq!(receipts, 1);
    assert_eq!(run_status, "cancelled");
    assert_eq!(task_state, "open");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_terminal_retry_cannot_omit_original_completion_note(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-note-omission-retry").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("complete summary"),
            Some("completion note"),
            true,
        ),
    )
    .await
    .expect("settle first terminal");

    let replay = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success("hsm_native_worker", Some("complete summary"), None, true),
    )
    .await;
    assert!(replay.is_err());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_concurrent_dispatch_admission_starts_exactly_one_run(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-concurrent-admission").await;
    let first_candidate = NativeWorkerDispatchIdentity::new();
    let second_candidate = NativeWorkerDispatchIdentity::new();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
    let spawn_admission = |candidate, barrier: std::sync::Arc<tokio::sync::Barrier>| {
        let pool = pool.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            begin_native_worker_dispatch(
                &pool,
                task_id,
                company_id,
                candidate,
                "worker-test",
                "hsm_native_worker",
                super::super::worker_lane::WorkerLane::Full,
            )
            .await
        })
    };
    let first = spawn_admission(first_candidate, barrier.clone());
    let second = spawn_admission(second_candidate, barrier.clone());
    barrier.wait().await;
    let first = first
        .await
        .expect("first admission joins")
        .expect("first admission");
    let second = second
        .await
        .expect("second admission joins")
        .expect("second admission");

    let identities = [first.identity(), second.identity()];
    assert_eq!(identities[0], identities[1]);
    assert_eq!(
        [first.started(), second.started()]
            .into_iter()
            .filter(|started| *started)
            .count(),
        1
    );
    let running: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE task_id=$1 AND company_id=$2 AND external_system='hsm' AND status='running'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count running admissions");
    assert_eq!(running, 1);
    let starts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_start'",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count start receipts");
    assert_eq!(starts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_active_dispatch_is_reused_without_second_receipt(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-active-reuse").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start first dispatch");
    let reused = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("reuse active dispatch");

    assert!(first.started());
    assert!(!reused.started());
    assert_eq!(first.identity(), reused.identity());
    let lease: (String, Uuid, Option<chrono::DateTime<Utc>>, Option<chrono::DateTime<Utc>>) =
            sqlx::query_as(
                "SELECT native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at FROM agent_runs WHERE id=$1",
            )
            .bind(first.identity().run_id)
            .fetch_one(&pool)
            .await
            .expect("read initialized lease identity");
    assert_eq!(
        lease.0,
        format!("native-worker:{}", first.identity().run_id)
    );
    assert_eq!(lease.1, first.identity().dispatch_generation);
    assert!(lease.2.is_some() && lease.3.is_some());
    let starts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_start'",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count start receipts");
    assert_eq!(starts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_expired_lease_reclaim_preserves_run_and_session_rotates_generation(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-expired-reclaim").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original dispatch");

    let fresh_retry = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("fresh lease remains a duplicate");
    assert!(!fresh_retry.started());
    assert_eq!(fresh_retry.identity(), first.identity());

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire first owner lease");

    let candidate = NativeWorkerDispatchIdentity::new();
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        candidate,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim expired lease");
    assert!(reclaimed.started());
    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first.identity().run_id);
    assert_eq!(
        reclaimed.identity().dispatch_generation,
        candidate.dispatch_generation
    );
    assert_ne!(
        reclaimed.identity().dispatch_generation,
        first.identity().dispatch_generation
    );
    assert_eq!(reclaimed.native_session_id(), first.native_session_id());

    let (run_id, session, generation): (Uuid, String, Uuid) = sqlx::query_as(
        "SELECT id,native_session_id,worker_lease_generation FROM agent_runs WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .fetch_one(&pool)
    .await
    .expect("read recovered authoritative identity");
    assert_eq!(run_id, first.identity().run_id);
    assert_eq!(session, first.native_session_id());
    assert_eq!(generation, reclaimed.identity().dispatch_generation);
    let (snapshot_run, snapshot_generation): (Uuid, Uuid) = sqlx::query_as(
        "SELECT run_id,dispatch_generation FROM task_run_snapshots WHERE task_id=$1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read recovered snapshot identity");
    assert_eq!(snapshot_run, first.identity().run_id);
    assert_eq!(
        snapshot_generation,
        reclaimed.identity().dispatch_generation
    );
    let events: Vec<String> =
        sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
            .bind(task_id)
            .fetch_all(&pool)
            .await
            .expect("read dispatch receipts");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.as_str() == "execution_start")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.as_str() == "execution_recovered")
            .count(),
        1
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn keyed_stale_reclaim_uses_a_fresh_dispatch_event_key(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "keyed-dispatch-event-key-reclaim").await;
    let intent = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:reclaim-1",
        "inspect the stale worker",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let envelope = test_worker_envelope_with_intent(&intent, "worker-test");
    let first_identity = NativeWorkerDispatchIdentity::new();
    let first = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        first_identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        Some(&intent),
    )
    .await
    .expect("start keyed dispatch");
    assert!(first.started());

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire keyed dispatch lease");

    let reclaim_identity = NativeWorkerDispatchIdentity::new();
    let reclaimed = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        reclaim_identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
        Some(&intent),
    )
    .await
    .expect("reclaim keyed dispatch without reusing the first event command key");
    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first.identity().run_id);

    let first_event_key = format!(
        "{}:dispatch:{}",
        intent.intent_id(),
        first_identity.dispatch_generation
    );
    let reclaim_event_key = format!(
        "{}:dispatch:{}",
        intent.intent_id(),
        reclaim_identity.dispatch_generation
    );
    let mut event_keys: Vec<String> = sqlx::query_scalar(
        "SELECT idempotency_key FROM company_event_command_envelopes
          WHERE company_id=$1 AND idempotency_key IN ($2,$3)",
    )
    .bind(company_id)
    .bind(&first_event_key)
    .bind(&reclaim_event_key)
    .fetch_all(&pool)
    .await
    .expect("load per-dispatch event command keys");
    event_keys.sort();
    let mut expected = vec![first_event_key, reclaim_event_key];
    expected.sort();
    assert_eq!(event_keys, expected);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn one_company_operation_key_cannot_start_two_task_targets_concurrently(pool: PgPool) {
    let (company_id, first_task_id) =
        seed_native_receipt_task(&pool, "company-wide-intent-reservation").await;
    let second_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Second target',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed second execution target");
    let first_intent = test_worker_execution_intent(
        company_id,
        first_task_id,
        "worker-request:company-wide-key-1",
        "execute the selected target",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let second_intent = test_worker_execution_intent(
        company_id,
        second_task_id,
        "worker-request:company-wide-key-1",
        "execute the selected target",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    assert_eq!(first_intent.intent_id(), second_intent.intent_id());
    assert_ne!(
        first_intent.request_fingerprint(),
        second_intent.request_fingerprint()
    );
    let first_envelope = test_worker_envelope_with_intent(&first_intent, "worker-test");
    let second_envelope = test_worker_envelope_with_intent(&second_intent, "worker-test");
    let first_pool = pool.clone();
    let second_pool = pool.clone();
    let first = async move {
        begin_native_worker_dispatch_with_resume_and_envelope(
            &first_pool,
            first_task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "hsm_native_worker",
            super::super::worker_lane::WorkerLane::Full,
            false,
            &first_envelope,
            Some(&first_intent),
        )
        .await
    };
    let second = async move {
        begin_native_worker_dispatch_with_resume_and_envelope(
            &second_pool,
            second_task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "hsm_native_worker",
            super::super::worker_lane::WorkerLane::Full,
            false,
            &second_envelope,
            Some(&second_intent),
        )
        .await
    };
    let (first, second) = tokio::join!(first, second);
    let outcomes = [first, second];
    assert_eq!(
        outcomes.iter().filter(|result| result.is_ok()).count(),
        1,
        "exactly one task may reserve the company-wide operation key: {outcomes:?}"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(
                result,
                Err(sqlx::Error::Protocol(message))
                    if message.as_str() == EXECUTION_INTENT_REPLAY_CONFLICT_PROTOCOL
            ))
            .count(),
        1,
        "the losing target must receive the typed intent conflict: {outcomes:?}"
    );
    let runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs_stored WHERE company_id=$1 AND external_system='hsm'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count company-wide intent runs");
    assert_eq!(runs, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn keyed_replay_with_changed_semantic_request_returns_conflict(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "keyed-semantic-replay-conflict").await;
    let original = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:semantic-conflict-1",
        "inspect the original request",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let envelope = test_worker_envelope_with_intent(&original, "worker-test");
    begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        Some(&original),
    )
    .await
    .expect("start original keyed request");

    let changed = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:semantic-conflict-1",
        "perform a different semantic request",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let authority = run_authority::RunAuthority::console(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("worker-test".to_string()),
            prompt: Some("perform a different semantic request".to_string()),
            ..Default::default()
        },
        test_worker_turn_context("worker-test", "principal-token:v1"),
        Some(changed),
    );
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .expect_err("same key with changed semantics must be refused");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "execution_intent_replay_conflict");

    let runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count semantic replay runs");
    assert_eq!(runs, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_terminal_intent_retry_returns_the_original_run(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "keyed-exact-terminal-intent-retry").await;
    let intent = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:terminal-retry-1",
        "complete the keyed request",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let envelope = test_worker_envelope_with_intent(&intent, "worker-test");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        Some(&intent),
    )
    .await
    .expect("start terminal retry fixture");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("complete summary"),
            Some("completion note"),
            true,
        ),
    )
    .await
    .expect("settle terminal retry fixture");

    sqlx::query(
        "INSERT INTO company_retention_policies
         (company_id,policy_key,subject_type,retention_days,action)
         VALUES($1,'intent-replay-retention','runs',1,'archive')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("enable short run presentation retention");
    let mut rebuild_tx = pool
        .begin()
        .await
        .expect("begin retained-run projection fixture");
    sqlx::query("SET LOCAL hsm.projection_rebuild_kind = 'run'")
        .execute(&mut *rebuild_tx)
        .await
        .expect("authorize retained-run projection fixture");
    sqlx::query("UPDATE agent_runs_stored SET finished_at=NOW()-interval '2 days' WHERE id=$1")
        .bind(identity.run_id)
        .execute(&mut *rebuild_tx)
        .await
        .expect("age terminal run past presentation retention");
    rebuild_tx
        .commit()
        .await
        .expect("commit retained-run projection fixture");
    let visible_runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(identity.run_id)
            .fetch_one(&pool)
            .await
            .expect("read retention-filtered run view");
    assert_eq!(
        visible_runs, 0,
        "fixture must hide the terminal run view row"
    );

    let authority = run_authority::RunAuthority::console(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("worker-test".to_string()),
            prompt: Some("complete the keyed request".to_string()),
            ..Default::default()
        },
        test_worker_turn_context("worker-test", "principal-token:v1"),
        Some(intent),
    );
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let replay = execute_worker_with_authority(&state, authority)
        .await
        .expect("exact terminal retry must reuse the original run");
    assert_eq!(replay.0["started"], false);
    assert_eq!(replay.0["reused"], true);
    assert_eq!(replay.0["run_id"], identity.run_id.to_string());
    assert_eq!(replay.0["terminal"], true);
    // The replay must carry the sealed memory projection from the original
    // envelope rather than silently dropping it.
    assert_eq!(
        replay.0["memory_evidence"]["status"], "explicitly_omitted",
        "the replay must project the envelope's sealed memory evidence"
    );
    assert_eq!(
        replay.0["memory_evidence"]["omission_reason"], "test_fixture",
        "the replayed evidence must be the original envelope's projection"
    );

    let (visible_runs, stored_runs): (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM agent_runs
               WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'),
             (SELECT count(*) FROM agent_runs_stored
               WHERE company_id=$1 AND task_id=$2 AND external_system='hsm')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count exact terminal replay runs");
    assert_eq!(
        visible_runs, 0,
        "retention must keep the terminal run hidden"
    );
    assert_eq!(stored_runs, 1, "exact replay must not create a second run");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn credential_rotation_preserves_exact_terminal_replay(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "keyed-credential-rotation-replay").await;
    let original = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:credential-rotation-1",
        "complete across credential rotation",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let envelope = test_worker_envelope_with_intent(&original, "worker-test");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        Some(&original),
    )
    .await
    .expect("start credential rotation fixture");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("credential rotation complete"),
            None,
            true,
        ),
    )
    .await
    .expect("settle credential rotation fixture");

    let rotated = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:credential-rotation-1",
        "complete across credential rotation",
        "worker-test",
        "principal-token:v2",
        &["company_os:tasks", "company_os:memory"],
    );
    let authority = run_authority::RunAuthority::console(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("worker-test".to_string()),
            prompt: Some("complete across credential rotation".to_string()),
            ..Default::default()
        },
        test_worker_turn_context("worker-test", "principal-token:v2"),
        Some(rotated),
    );
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let replay = execute_worker_with_authority(&state, authority)
        .await
        .expect("rotated credential must remain an exact replay");
    assert_eq!(replay.0["reused"], true);
    assert_eq!(replay.0["run_id"], identity.run_id.to_string());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_intent_replay_rejects_execution_envelope_projection_drift(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "keyed-terminal-envelope-drift").await;
    let intent = test_worker_execution_intent(
        company_id,
        task_id,
        "worker-request:terminal-drift-1",
        "verify terminal replay integrity",
        "worker-test",
        "principal-token:v1",
        &["company_os:tasks"],
    );
    let envelope = test_worker_envelope_with_intent(&intent, "worker-test");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        Some(&intent),
    )
    .await
    .expect("start terminal drift fixture");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "hsm_native_worker",
            Some("terminal drift fixture complete"),
            None,
            true,
        ),
    )
    .await
    .expect("settle terminal drift fixture");
    let mut rebuild_tx = pool
        .begin()
        .await
        .expect("begin run projection drift fixture");
    sqlx::query("SET LOCAL hsm.projection_rebuild_kind = 'run'")
        .execute(&mut *rebuild_tx)
        .await
        .expect("authorize run projection drift fixture");
    sqlx::query(
        "UPDATE agent_runs_stored
            SET meta=jsonb_set(meta,'{execution_envelope_digest}',to_jsonb($2::text),true)
          WHERE company_id=$1 AND id=$3",
    )
    .bind(company_id)
    .bind("sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff")
    .bind(identity.run_id)
    .execute(&mut *rebuild_tx)
    .await
    .expect("drift terminal execution envelope digest");
    rebuild_tx
        .commit()
        .await
        .expect("commit run projection drift fixture");

    let authority = run_authority::RunAuthority::console(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("worker-test".to_string()),
            prompt: Some("verify terminal replay integrity".to_string()),
            ..Default::default()
        },
        test_worker_turn_context("worker-test", "principal-token:v1"),
        Some(intent),
    );
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .expect_err("terminal replay must reject a drifted execution envelope");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "execution_intent_replay_evidence_invalid");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_reclaim_preserves_persisted_execution_envelope_and_rejects_corruption(
    pool: PgPool,
) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-envelope-reclaim").await;
    let budget_agent_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,'envelope-worker','recovery-specialist','active')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed custom-envelope accountable agent");
    let context_prefix = "custom persisted context".to_string();
    let prompt_raw = "custom persisted recovery prompt".to_string();
    let envelope = NativeWorkerExecutionEnvelope {
        schema: NativeWorkerExecutionEnvelope::SCHEMA.into(),
        runtime_surface: RuntimeSurface::Console,
        execution_intent: None,
        actor: "envelope-worker".into(),
        base_task: "custom base task".into(),
        skill_slug: "operator-chat".into(),
        shared_package: None,
        ralph_iterations: 7,
        risk_level: Some("critical".into()),
        worker_lane: super::super::worker_lane::WorkerLane::Full.as_str().into(),
        execution_backend: "coding_worker".into(),
        task_spec_for_ralph: "custom Ralph task".into(),
        high_risk: true,
        context_digest: format!("sha256:{:x}", Sha256::digest(context_prefix.as_bytes())),
        context_prefix: context_prefix.clone(),
        skill_instruction_block: String::new(),
        prompt_digest: format!("sha256:{:x}", Sha256::digest(prompt_raw.as_bytes())),
        prompt_raw: prompt_raw.clone(),
        capability_resolution: json!({"admission":"eligible","tool":"custom-tool"}),
        workflow_definition_refs: Vec::new(),
        approval_snapshot: json!({"requires_human":false,"risk":"critical"}),
        budget_agent_id,
        budget_agent_name: "envelope-worker".into(),
        budget_agent_role: "recovery-specialist".into(),
        budget_monthly_cents: Some(12_345),
        effective_prompt_receipt: Some(
            super::super::prompt_receipts::EffectivePromptReceipt::new(
                "native_worker",
                prompt_raw.as_bytes(),
                &[],
            )
            .expect("custom prompt receipt"),
        ),
        runtime_policy_prompt_snapshot: None,
        prepared_knowledge: None,
        trace_skill_candidate: None,
        host_model_binding: Some(json!({
            "schema": super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1,
            "provider": "codex",
            "model": "codex/test-model",
            "effective_model": "codex/test-model",
            "source": super::super::host_model_binding::SOURCE_CODEX_HOST,
            "attestation": {"authority":"codex","reference":"sha256:codex-test"},
            "fallback_policy": "deny",
            "requested_model": "codex/test-model"
        })),
        context_accounting: Some(native_context_accounting(
            &prompt_raw,
            &context_prefix,
            &json!({"admission":"eligible","tool":"custom-tool"}),
            "custom base task",
        )),
        memory_evidence: Some(
            super::super::memory_arbitrator::WorkerMemoryInjectionEvidence::omitted("test_fixture"),
        ),
    };
    let expected_digest = envelope.digest().expect("digest custom envelope");
    let first_identity = NativeWorkerDispatchIdentity::new();
    let first = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        first_identity,
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        None,
    )
    .await
    .expect("start custom-envelope dispatch");
    assert!(first.started());
    assert_eq!(first.execution_envelope(), &envelope);
    assert_eq!(first.execution_envelope_digest(), expected_digest);
    let original_session = first.native_session_id().to_string();

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(first_identity.run_id)
    .execute(&pool)
    .await
    .expect("expire custom-envelope dispatch");
    let reclaim_identity = NativeWorkerDispatchIdentity::new();
    let reclaimed = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        reclaim_identity,
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
        None,
    )
    .await
    .expect("reclaim custom-envelope dispatch");

    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first_identity.run_id);
    assert_eq!(
        reclaimed.identity().dispatch_generation,
        reclaim_identity.dispatch_generation
    );
    assert_ne!(
        reclaimed.identity().dispatch_generation,
        first_identity.dispatch_generation
    );
    assert_eq!(reclaimed.native_session_id(), original_session);
    assert_eq!(reclaimed.execution_backend(), "coding_worker");
    assert_eq!(reclaimed.execution_envelope(), &envelope);
    assert_eq!(reclaimed.execution_envelope_digest(), expected_digest);
    assert_eq!(reclaimed.execution_envelope().prompt_raw, prompt_raw);
    assert_eq!(
        reclaimed.execution_envelope().skill_slug,
        envelope.skill_slug,
        "reclaim must preserve the exact admitted skill snapshot",
    );
    assert_eq!(reclaimed.execution_envelope().skill_slug, "operator-chat");
    assert_eq!(reclaimed.execution_envelope().ralph_iterations, 7);
    assert_eq!(
        reclaimed.execution_envelope().risk_level.as_deref(),
        Some("critical")
    );
    assert_eq!(
        reclaimed.execution_envelope().worker_lane,
        super::super::worker_lane::WorkerLane::Full.as_str()
    );

    let persisted: (SqlxJson<Value>, String) = sqlx::query_as(
        "SELECT meta->'execution_envelope',meta->>'execution_envelope_digest' FROM agent_runs WHERE id=$1",
    )
    .bind(first_identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("read persisted execution envelope");
    assert_eq!(
        serde_json::from_value::<NativeWorkerExecutionEnvelope>(persisted.0 .0)
            .expect("decode persisted envelope"),
        envelope
    );
    assert_eq!(persisted.1, expected_digest);

    sqlx::query(
        r#"UPDATE agent_runs
              SET meta=jsonb_set(meta,'{execution_envelope,prompt_raw}',
                                 to_jsonb('tampered prompt'::text),false)
            WHERE id=$1"#,
    )
    .bind(first_identity.run_id)
    .execute(&pool)
    .await
    .expect("tamper persisted envelope");
    let tampered = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
        None,
    )
    .await;
    assert!(
        matches!(&tampered, Err(sqlx::Error::Protocol(message)) if message.contains("execution envelope failed integrity validation")),
        "tampered persisted envelope must fail closed: {tampered:?}"
    );

    // Dropping the envelope outright also drops
    // `meta->'execution_envelope'->'host_model_binding'`, which
    // `company_run_host_model_binding_immutable` refuses on any ordinary
    // UPDATE — correctly, since that is exactly "change a run's model
    // authority mid-run". The assertion below needs the key genuinely absent
    // (it expects `RowNotFound`, not the integrity-validation failure proven
    // above), so take the schema's own sanctioned route: a `run` projection
    // rebuild, which the trigger honours for an `hsm_admin` session.
    let mut rebuild_tx = pool.begin().await.expect("begin projection rebuild");
    sqlx::query("SET LOCAL hsm.projection_rebuild_kind = 'run'")
        .execute(&mut *rebuild_tx)
        .await
        .expect("authorize run projection rebuild");
    sqlx::query("UPDATE agent_runs SET meta=meta-'execution_envelope' WHERE id=$1")
        .bind(first_identity.run_id)
        .execute(&mut *rebuild_tx)
        .await
        .expect("remove persisted envelope");
    rebuild_tx
        .commit()
        .await
        .expect("commit run projection rebuild");
    let missing = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
        None,
    )
    .await;
    assert!(
        matches!(missing, Err(sqlx::Error::RowNotFound)),
        "missing persisted envelope must fail closed: {missing:?}"
    );
    let native_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count authoritative native runs");
    assert_eq!(native_runs, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_reclaim_rejects_prior_generation_heartbeat_receipts_and_terminal(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-zombie-fence").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original dispatch");
    let old_identity = first.identity();
    let old_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        old_identity,
        first.native_session_id().to_string(),
    )
    .expect("construct original lease-bound journal scope");
    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(old_identity.run_id)
    .execute(&pool)
    .await
    .expect("expire first owner lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim expired owner");

    assert!(
        renew_native_worker_lease(&pool, task_id, company_id, old_identity)
            .await
            .is_err()
    );
    let mut event = crate::runtime_control::CompletionEvent::tool_start(
        "bash",
        "zombie-call",
        "starting".to_string(),
    );
    event.task_key = Some(old_identity.correlation_key());
    assert!(persist_native_live_receipt_for_run(
        &pool,
        task_id,
        company_id,
        old_identity,
        "worker-test",
        None,
        event,
    )
    .await
    .is_err());
    assert!(settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        old_identity,
        "worker-test",
        NativeWorkerTerminal::success("hsm_native_worker", Some("zombie"), None, false),
    )
    .await
    .is_err());
    let stale_cycle = old_scope.call(99);
    let stale_checkpoint = stale_cycle
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                key: stale_cycle.key().clone(),
                call_id: "zombie-tool-boundary".to_string(),
                tool_name: "bash".to_string(),
                arguments: json!({"command":"must-not-run"}),
            },
        )
        .await
        .expect_err("prior generation cannot admit another tool boundary");
    assert!(stale_checkpoint
        .to_string()
        .contains("lease generation is stale"));

    renew_native_worker_lease(&pool, task_id, company_id, reclaimed.identity())
        .await
        .expect("current owner can heartbeat");
    let heartbeats: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM task_events
           WHERE task_id=$1 AND company_id=$2
             AND event_type='execution_heartbeat'
             AND payload->>'run_id'=$3
             AND payload->>'dispatch_generation'=$4"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(reclaimed.identity().run_id.to_string())
    .bind(reclaimed.identity().dispatch_generation.to_string())
    .fetch_one(&pool)
    .await
    .expect("count immutable heartbeat receipts");
    assert_eq!(heartbeats, 1);
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        reclaimed.identity(),
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("recovered error")),
    )
    .await
    .expect("current owner can settle");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn credential_boundary_tool_refusal_writes_dispatch_refused_receipt(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-credential-boundary-refusal").await;
    let dispatch = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start native dispatch");
    let identity = dispatch.identity();
    let mut event = crate::runtime_control::CompletionEvent::tool_completion_with_output(
        "test_tool",
        "credential-boundary-call",
        false,
        "credential boundary denied model tool".to_owned(),
        0,
    );
    event.task_key = Some(identity.correlation_key());
    event.structured_data = Some(json!({
        "reason_code": "credential_boundary_tool_denied"
    }));
    persist_native_live_receipt_for_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        None,
        event,
    )
    .await
    .expect("persist credential boundary refusal");

    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused' ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("dispatch refusal receipt");
    assert_eq!(payload["reason"], "credential_boundary_tool_denied");
    assert_eq!(payload["code"], "credential_boundary_tool_denied");
    assert_eq!(payload["tool_name"], "test_tool");
    assert_eq!(payload["call_id"], "credential-boundary-call");
    assert_eq!(payload["run_id"], identity.run_id.to_string());
    assert_eq!(
        payload["dispatch_generation"],
        identity.dispatch_generation.to_string()
    );
    assert_eq!(payload["runtime_surface"], "native_worker");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_lease_heartbeat_does_not_invert_task_and_run_locks(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-heartbeat-lock-order").await;
    let identity = NativeWorkerDispatchIdentity::new();
    sqlx::query(
        r#"INSERT INTO agent_runs(
               id,company_id,task_id,external_system,status,meta,
               worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at)
           VALUES($1,$2,$3,'hsm','running',jsonb_build_object(
                      'dispatch_generation',$4::text,
                      'host_model_binding',$5::jsonb
                  ),
                  $4,NOW()+interval '5 minutes',NOW())"#,
    )
    .bind(identity.run_id)
    .bind(company_id)
    .bind(task_id)
    .bind(identity.dispatch_generation)
    .bind(SqlxJson(test_native_host_model_binding()))
    .execute(&pool)
    .await
    .expect("seed running native lease");

    // Telemetry follows the canonical task -> run order. Holding the task row
    // makes an old heartbeat (run -> event/task) expose the production cycle.
    let mut telemetry = pool.begin().await.expect("begin telemetry transaction");
    sqlx::query("SET LOCAL deadlock_timeout='100ms'")
        .execute(&mut *telemetry)
        .await
        .expect("set deterministic deadlock timeout");
    sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *telemetry)
        .await
        .expect("lock task for telemetry");

    let heartbeat_pool = pool.clone();
    let heartbeat = tokio::spawn(async move {
        renew_native_worker_lease(&heartbeat_pool, task_id, company_id, identity).await
    });

    // Wait until the heartbeat is blocked on one of the two lock-order edges.
    // Before the fix this is the event-sequence UPDATE while the heartbeat owns
    // the run row; after the fix it is the initial task FOR UPDATE.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let blocked: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1
                   FROM pg_stat_activity
                   WHERE datname=current_database()
                     AND wait_event_type='Lock'
                     AND (
                       query LIKE '%next_event_seq = next_event_seq + 1%'
                       OR query LIKE '%SELECT id FROM tasks%FOR UPDATE%'
                     )
               )"#,
        )
        .fetch_one(&pool)
        .await
        .expect("inspect heartbeat lock wait");
        if blocked {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "heartbeat must reach its task/run lock boundary"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    // This read must remain possible while the telemetry transaction owns the
    // task row. The old heartbeat owns the run row at this point, so PostgreSQL
    // detects a deadlock here instead of allowing the read to complete.
    let status: String = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        sqlx::query_scalar(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND id=$3 FOR SHARE",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(identity.run_id)
        .fetch_one(&mut *telemetry),
    )
    .await
    .expect("telemetry status read must not wait indefinitely")
    .expect("heartbeat must not hold the run lock before taking the task lock");
    assert_eq!(status, "running");

    telemetry
        .commit()
        .await
        .expect("commit telemetry transaction");
    heartbeat
        .await
        .expect("heartbeat task joins")
        .expect("current owner heartbeat commits");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_reclaim_reopens_same_private_session_and_reuses_completed_tool_result(
    pool: PgPool,
) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credentials = personal_recovery_tests::RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credentials_id = personal_recovery_tests::RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-reclaim-tool-cycle-test",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-reclaim-private-journal").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original dispatch");
    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire original lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim exact run/session");

    let scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        reclaimed.identity(),
        reclaimed.native_session_id().to_string(),
    )
    .expect("reclaimed session scope is valid");
    let call_scope = scope.call(7);
    let call_id = "recovered-stable-call".to_string();
    let key = call_scope.key().clone();
    call_scope
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                key: key.clone(),
                call_id: call_id.clone(),
                tool_name: "recovered_journal_tool".to_string(),
                arguments: json!({}),
            },
        )
        .await
        .expect("persist completed replay call");
    call_scope
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolClaim {
                key: key.clone(),
                call_id: call_id.clone(),
                destructive: true,
            },
        )
        .await
        .expect("persist completed replay claim");
    call_scope
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                key,
                call_id: call_id.clone(),
                tool_name: "recovered_journal_tool".to_string(),
                status: "succeeded".to_string(),
                duration_ms: 1,
                output: serde_json::to_value(ToolOutput::success("recovered durable result"))
                    .expect("serialize durable output"),
            },
        )
        .await
        .expect("persist completed replay result");

    let executions = Arc::new(AtomicUsize::new(0));
    let mut registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    registry.register(Arc::new(RecoveredJournalTool {
        executions: executions.clone(),
    }));
    registry.set_private_tool_cycle_journal_scope(scope);
    registry
        .bind_private_tool_cycle_call(&call_id, 7)
        .expect("bind recovered private call");
    let replay = registry
        .execute(ToolCall {
            name: "recovered_journal_tool".to_string(),
            parameters: json!({}),
            call_id,
            harness_run: None,
            idempotency_key: Some("recovered-stable-call".to_string()),
        })
        .await;
    assert!(replay.output.success);
    assert_eq!(replay.output.result, "recovered durable result");
    assert_eq!(
        executions.load(Ordering::SeqCst),
        0,
        "same-session completed result must never execute after reclaim"
    );

    // Use the registry configured from the reclaimed admission, rather
    // than a newly minted run/session, to prove that provider recovery
    // uses the preserved native session identity as well. This route is
    // reconcile-only: the only permitted continuation is an encrypted
    // accepted response, never a retrieval/retry call.
    let provider_response = "reclaimed private provider response";
    assert!(registry
        .checkpoint_private_provider_dispatch_intent(8)
        .await
        .expect("persist reclaimed provider dispatch intent"));
    registry
        .checkpoint_private_provider_accepted_response(8, provider_response)
        .await
        .expect("persist reclaimed encrypted provider response");
    assert!(matches!(
        registry
            .recover_private_provider_turn(8)
            .await
            .expect("replay reclaimed encrypted provider response"),
        Some(
            crate::company_os::provider_recovery::RecoveredProviderTurn::ReplayAcceptedResponse { ref response }
        ) if response == provider_response
    ));
    let public_provider_records: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=8",
        )
        .bind(company_id)
        .bind(reclaimed.identity().run_id)
        .bind(reclaimed.native_session_id())
        .fetch_one(&pool)
        .await
        .expect("load reclaimed provider public records");
    let public_provider_text = public_provider_records.to_string();
    assert!(public_provider_text.contains("provider_resume_receipt"));
    assert!(!public_provider_text.contains(provider_response));
    assert!(!public_provider_text.contains("native-provider-key"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_terminal_predecessor_allows_new_generation_when_task_is_open(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-terminal-generation").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start predecessor");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        first.identity(),
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("expected test failure")),
    )
    .await
    .expect("terminalize predecessor and reopen task");
    let next = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start successor");

    assert!(next.started());
    assert_ne!(first.identity(), next.identity());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_error_settlement_atomically_restores_task_open(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-error-restores-open").await;
    let admission = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start dispatch");

    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        admission.identity(),
        "worker-test",
        NativeWorkerTerminal::error("hsm_native_worker", Some("stable_error")),
    )
    .await
    .expect("settle error");

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load restored task");
    assert_eq!(state, "open");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_success_rejects_task_already_marked_done(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-success-rejects-done").await;
    let admission = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start dispatch");
    sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("simulate competing completion");

    let result = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        admission.identity(),
        "worker-test",
        NativeWorkerTerminal::success("hsm_native_worker", Some("done"), Some("done"), true),
    )
    .await;

    assert!(result.is_err());
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(admission.identity().run_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled back run");
    assert_eq!(run_status, "running");
}

/// Crosses the live Phase-6/worker seam with one deterministic native turn.
///
/// The source frame/checkpoint and parent publication are intentionally seeded
/// as already-settled evidence; their writers are covered by their owning
/// suites.  Everything after successor preparation uses the production branch
/// claim, native admission, broker clone, terminal settlement, and successor
/// lineage functions.  The operator-capability prompt takes the local reply
/// path, so the proof does not spend on or depend on an external provider.
#[cfg(unix)]
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn prepared_branch_worker_route_clones_settles_and_binds_successor_lineage(pool: PgPool) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credentials = personal_recovery_tests::RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credentials_id = personal_recovery_tests::RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "prepared-branch-worker-test",
    );
    let browser = crate::tools::browser_tools::test_fixture::BrowserbaseFixture::start().await;
    let _browser_provider =
        personal_recovery_tests::RestoredEnvVar::set("HSM_BROWSER_PROVIDER", "browserbase");
    let _browser_key = personal_recovery_tests::RestoredEnvVar::set(
        "BROWSERBASE_API_KEY",
        "fixture-browserbase-key",
    );
    let _browser_api = personal_recovery_tests::RestoredEnvVar::set(
        "HSM_BROWSERBASE_API_BASE",
        browser.api_base(),
    );
    let _llm_output_price = personal_recovery_tests::RestoredEnvVar::set(
        crate::company_os::spend::OUTPUT_PRICE_ENV,
        "0",
    );
    let previous_publication_root = std::env::var_os("HSM_CODING_WORKER_PUBLICATION_ROOT");
    struct PublicationRootRestore(Option<std::ffi::OsString>);
    impl Drop for PublicationRootRestore {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("HSM_CODING_WORKER_PUBLICATION_ROOT", value),
                None => std::env::remove_var("HSM_CODING_WORKER_PUBLICATION_ROOT"),
            }
        }
    }
    let _publication_root_restore = PublicationRootRestore(previous_publication_root);

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'prepared branch integration') RETURNING id",
    )
    .bind(format!("prepared-branch-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .expect("integration company");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,2,100)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    // Fresh unattended native dispatch fail-closes when the company has no
    // adopted model: `resolve_native_worker_host_model_binding` refuses with
    // `host_model_authority_invalid` before the prepared-branch route under
    // test is exercised. A plain insert is the sanctioned fixture shape — the
    // AFTER INSERT trigger appends the baseline adoption event itself.
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) VALUES($1,'qwen2.5:1.5b','test')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("adopt company model for unattended dispatch");
    let owner = super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
        .await
        .expect("owner bootstrap");
    let owner_token = owner["principal_token"]
        .as_str()
        .expect("owner principal token");
    let mut owner_headers = HeaderMap::new();
    owner_headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        owner_token.parse().expect("principal header"),
    );
    let owner_admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "owner".to_string(),
        platform_authority: false,
    };
    // The canary/Gate authority is deliberately sealed against the runtime
    // role. A SQLx company is created after migrations, so enroll this
    // show-once owner token through the migration-authority fixture boundary
    // before exercising the authenticated Gate path.
    // The sealed canary authority table is intentionally not runtime-writable,
    // and in an `#[sqlx::test]` database it is owned by the connecting role.
    // Switching to `hsm_company_migration_owner` here therefore *drops* the
    // privilege this insert needs instead of gaining it, so the fixture enrolls
    // while still connected as the owning migration authority — the same shape
    // `flywheel_selector::canary_tests` uses.
    let mut gate_authority_tx = pool.begin().await.expect("Gate authority transaction");
    sqlx::query(
        r#"INSERT INTO company_flywheel_canary_admin_authorities(
               company_id,principal_token_id,principal_id,principal_name,
               principal_role,token_hash,token_expires_at
           )
           SELECT token.company_id,token.id,token.principal_id,agent.name,
                  lower(agent.role),token.token_hash,token.expires_at
             FROM company_principal_tokens token
             JOIN company_agents agent
               ON agent.company_id=token.company_id AND agent.id=token.principal_id
            WHERE token.company_id=$1
              AND token.token_hash=encode(sha256(convert_to($2,'UTF8')),'hex')
              AND token.principal_kind='company_agent'
              AND token.status='active'
              AND agent.status='active' AND lower(agent.role) IN ('owner','admin')"#,
    )
    .bind(company_id)
    .bind(owner_token)
    .execute(&mut *gate_authority_tx)
    .await
    .expect("Gate authority enrollment");
    gate_authority_tx
        .commit()
        .await
        .expect("Gate authority commit");

    let source = r#"---
name: Prepared branch integration
version: 1
---

```hsm-workflow
<Sequence id="delivery">
  <Task id="work" />
</Sequence>
```
"#;
    let compiled = company_os_core::workflow_definition::compile_workflow_markdown(source)
        .expect("integration definition compiles");
    let definition_hash = compiled.content_hash().to_string();
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,$2,'integration') RETURNING id",
    )
    .bind(company_id)
    .bind(format!("prepared-branch-{}", Uuid::new_v4().simple()))
    .fetch_one(&pool)
    .await
    .expect("definition");
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_definition_versions(
               company_id,definition_id,version,source_text,source_hash,
               definition_hash,compiled_ir,created_by
           ) VALUES($1,$2,1,$3,$4,$5,$6,'integration') RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(source)
    .bind(format!("sha256:{}", "a".repeat(64)))
    .bind(&definition_hash)
    .bind(sqlx::types::Json(
        serde_json::to_value(compiled.definition()).expect("compiled IR"),
    ))
    .fetch_one(&pool)
    .await
    .expect("definition version");
    let definition_slug: String = sqlx::query_scalar(
        "SELECT slug FROM company_workflow_definitions WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(definition_id)
    .fetch_one(&pool)
    .await
    .expect("definition slug");
    let capability_refs = json!([{
        "kind": "workflow_definition",
        "workflow_definition_id": definition_id,
        "workflow_definition_version_id": version_id,
        "ref": definition_slug,
        "version": 1,
        "content_hash": definition_hash,
        "required": true,
    }]);

    let parent_task: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,owner_persona,capability_refs
           ) VALUES($1,'prepared branch parent','done',1,'owner',$2)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(sqlx::types::Json(capability_refs.clone()))
    .fetch_one(&pool)
    .await
    .expect("parent task");
    let parent_run: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,external_system,status,finished_at
           ) VALUES($1,$2,'hsm','success',clock_timestamp()) RETURNING id"#,
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .expect("parent run");

    // Two contiguous parent events give the fork a real immutable prefix.
    for (event_seq, event_type) in [(1_i64, "workflow_started"), (2_i64, "workflow_finished")] {
        sqlx::query(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,phase,payload
               ) VALUES($1,$2,$3,$4,$5,'workflow','{}'::jsonb)"#,
        )
        .bind(parent_run)
        .bind(company_id)
        .bind(parent_task)
        .bind(event_seq)
        .bind(event_type)
        .execute(&pool)
        .await
        .expect("parent event");
    }

    let source_frame_id = Uuid::new_v4();
    let source_output_digest = format!("sha256:{}", "b".repeat(64));
    sqlx::query(
        r#"INSERT INTO company_workflow_frames(
               id,company_id,workflow_run_id,workflow_task_id,
               workflow_definition_id,workflow_definition_version_id,
               definition_version,definition_hash,node_id,node_kind,node_order,
               attempt,status,start_event_seq,end_event_seq,output_digest,finished_at
           ) VALUES($1,$2,$3,$4,$5,$6,1,$7,'delivery','sequence',0,1,
                    'succeeded',1,2,$8,clock_timestamp())"#,
    )
    .bind(source_frame_id)
    .bind(company_id)
    .bind(parent_run)
    .bind(parent_task)
    .bind(definition_id)
    .bind(version_id)
    .bind(&definition_hash)
    .bind(&source_output_digest)
    .execute(&pool)
    .await
    .expect("terminal source frame");
    let source_snapshot: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_snapshots(
               company_id,task_id,run_id,workflow,source_system,version,hash
           ) VALUES($1,$2,$3,'prepared-branch','integration',1,$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(parent_task)
    .bind(parent_run)
    .bind(format!("sha256:{}", "c".repeat(64)))
    .fetch_one(&pool)
    .await
    .expect("source snapshot");

    let mut checkpoint_tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .expect("checkpoint tenant transaction");
    let checkpoint: sqlx::types::Json<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_checkpoint_bind($1,$2,NULL,$3,$4,NULL,$5,'owner')",
    )
    .bind(company_id)
    .bind(source_frame_id)
    .bind(source_snapshot)
    .bind(&definition_hash)
    .bind(&source_output_digest)
    .fetch_one(&mut *checkpoint_tx)
    .await
    .expect("source checkpoint");
    checkpoint_tx.commit().await.expect("checkpoint commit");
    let source_checkpoint_id: Uuid = checkpoint.0["checkpoint"]["id"]
        .as_str()
        .expect("checkpoint id")
        .parse()
        .expect("checkpoint UUID");

    let branch_specs = vec![
        super::super::run_fork::ForkBranchSpec {
            label: "a-primary".to_string(),
            workspace_slug: format!("workspace-{}", "d".repeat(32)),
            budget_scope: "fork/a-primary".to_string(),
        },
        super::super::run_fork::ForkBranchSpec {
            label: "b-alternate".to_string(),
            workspace_slug: format!("workspace-{}", "e".repeat(32)),
            budget_scope: "fork/b-alternate".to_string(),
        },
    ];
    let prepared = super::super::run_fork_execution::prepare_successor_fork(
        &pool,
        company_id,
        parent_run,
        source_frame_id,
        source_checkpoint_id,
        "owner",
        &branch_specs,
    )
    .await
    .expect("successor fork preparation");
    assert_eq!(prepared.execution.intents.len(), 2);
    let branch_ids = [prepared.fork.branch_ids[0], prepared.fork.branch_ids[1]];

    // Build a broker-private published parent workspace and its governed
    // publication row. The production worker path will create the child clone.
    let vault_root = tempfile::tempdir().expect("broker vault");
    std::fs::set_permissions(vault_root.path(), std::fs::Permissions::from_mode(0o700))
        .expect("vault permissions");
    for child in [
        "repositories",
        "staging",
        "published",
        "rewinds",
        "executables",
    ] {
        let path = vault_root.path().join(child);
        std::fs::create_dir(&path).expect("vault child");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("vault child permissions");
    }
    let published_root = vault_root.path().join("published");
    let parent_workspace_slug = format!("workspace-{}", "a".repeat(32));
    let parent_workspace = published_root.join(&parent_workspace_slug);
    std::fs::create_dir(&parent_workspace).expect("parent workspace");
    std::fs::set_permissions(&parent_workspace, std::fs::Permissions::from_mode(0o700))
        .expect("parent workspace permissions");
    std::fs::write(parent_workspace.join("seed.txt"), "prepared branch\n")
        .expect("parent workspace file");
    std::fs::set_permissions(
        parent_workspace.join("seed.txt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .expect("parent file permissions");
    let parent_metadata = std::fs::symlink_metadata(&parent_workspace).expect("parent metadata");
    let parent_digest = super::super::vcs_broker::digest_broker_content_root(&parent_workspace)
        .expect("parent digest");
    let repository_id = Uuid::new_v4();
    let mut admin_tx = pool.begin().await.expect("repository admin transaction");
    sqlx::query("SET LOCAL ROLE hsm_admin")
        .execute(&mut *admin_tx)
        .await
        .expect("hsm admin role");
    sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
        .bind(company_id)
        .bind(repository_id)
        .bind(format!("/broker/repositories/{repository_id}"))
        .bind("0".repeat(64))
        .execute(&mut *admin_tx)
        .await
        .expect("repository registration");
    admin_tx.commit().await.expect("repository commit");
    let mut publication_tx = pool.begin().await.expect("publication transaction");
    sqlx::query("SET LOCAL ROLE hsm_vcs_ledger_owner")
        .execute(&mut *publication_tx)
        .await
        .expect("ledger owner role");
    sqlx::query(
        r#"INSERT INTO company_vcs_broker_publications(
               company_id,request_id,repository_id,repository_generation,
               task_id,run_id,agent_id,workspace_generation,workspace_slug,
               backend,state,content_digest,vcs_commit_id,successor_device,
               successor_inode,completed_at
           ) VALUES($1,$2,$3,7,$4,$5,'parent-agent',3,$6,'git','completed',
                    $7,$8,$9,$10,clock_timestamp())"#,
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .bind(repository_id)
    .bind(parent_task)
    .bind(parent_run)
    .bind(&parent_workspace_slug)
    .bind(&parent_digest)
    .bind("0".repeat(40))
    .bind(i64::try_from(parent_metadata.dev()).expect("parent device"))
    .bind(i64::try_from(parent_metadata.ino()).expect("parent inode"))
    .execute(&mut *publication_tx)
    .await
    .expect("parent publication");
    publication_tx.commit().await.expect("publication commit");
    std::env::set_var("HSM_CODING_WORKER_PUBLICATION_ROOT", &published_root);

    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let worker_body = ExecuteTaskWorkerBody {
        actor: Some("owner".to_string()),
        prompt: Some("What can you do?".to_string()),
        backend: Some("hsm_native_worker".to_string()),
        worker_lane: Some("full".to_string()),
        ..ExecuteTaskWorkerBody::default()
    };
    let (first_response, captured_first_run_id, first_worker_task) =
        capture_native_worker_for_test(post_execute_prepared_branch(
            State(state.clone()),
            Path((company_id, branch_ids[0])),
            owner_headers.clone(),
            Extension(owner_admission.clone()),
            Json(worker_body.clone()),
        ))
        .await;
    let first_response = first_response
        .expect("first canonical prepared-branch worker route")
        .0;
    let first_run_id = first_response["run_id"]
        .as_str()
        .expect("first branch run id")
        .parse::<Uuid>()
        .expect("first branch run UUID");
    assert_eq!(captured_first_run_id, first_run_id);
    first_worker_task
        .await
        .expect("join first prepared-branch worker");
    assert_successful_run_and_released_environment(&pool, company_id, first_run_id).await;

    // One bot may own only one live computer lease. Run the second prepared
    // branch after the first branch has reached terminal cleanup; the fork
    // isolation assertions below still cross both real worker lifecycles.
    let (second_response, captured_second_run_id, second_worker_task) =
        capture_native_worker_for_test(post_execute_prepared_branch(
            State(state),
            Path((company_id, branch_ids[1])),
            owner_headers,
            Extension(owner_admission),
            Json(worker_body),
        ))
        .await;
    let second_response = second_response
        .expect("second canonical prepared-branch worker route")
        .0;
    let responses = [first_response, second_response];
    for (branch_id, response) in branch_ids.iter().zip(responses.iter()) {
        assert_eq!(response["branch_id"], json!(*branch_id));
        assert_eq!(
            response["workspace_slug"],
            json!(branch_workspace_slug(&pool, company_id, *branch_id).await)
        );
        assert_eq!(response["started"], json!(true));
    }
    let branch_run_ids = [
        responses[0]["run_id"]
            .as_str()
            .expect("first branch run id")
            .parse::<Uuid>()
            .expect("first branch run UUID"),
        responses[1]["run_id"]
            .as_str()
            .expect("second branch run id")
            .parse::<Uuid>()
            .expect("second branch run UUID"),
    ];

    assert_eq!(captured_second_run_id, branch_run_ids[1]);
    second_worker_task
        .await
        .expect("join second prepared-branch worker");
    assert_successful_run_and_released_environment(&pool, company_id, branch_run_ids[1]).await;
    assert_eq!(browser.created_count(), 2);
    assert_eq!(browser.closed_count(), 2);
    assert_eq!(browser.active_count(), 0);
    browser.shutdown().await;

    let mut branch_task_ids = Vec::with_capacity(branch_ids.len());
    let mut branch_workspace_slugs = Vec::with_capacity(branch_ids.len());
    for branch_id in branch_ids.iter().copied() {
        let (branch_task_id, workspace_slug): (Uuid, String) = sqlx::query_as(
            r#"SELECT intent.branch_task_id, branch.workspace_slug
                 FROM company_os_run_fork_branch_execution_intents intent
                 JOIN company_os_run_fork_branches branch
                   ON branch.company_id=intent.company_id AND branch.id=intent.branch_id
                WHERE intent.company_id=$1 AND intent.branch_id=$2"#,
        )
        .bind(company_id)
        .bind(branch_id)
        .fetch_one(&pool)
        .await
        .expect("branch identity");
        branch_task_ids.push(branch_task_id);
        branch_workspace_slugs.push(workspace_slug);
    }

    for (index, ((branch_task_id, branch_workspace_slug), branch_run_id)) in branch_task_ids
        .iter()
        .zip(branch_workspace_slugs.iter())
        .zip(branch_run_ids.iter())
        .enumerate()
    {
        let task_state: String =
            sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(branch_task_id)
                .fetch_one(&pool)
                .await
                .expect("branch task state");
        assert_eq!(task_state, "done");
        let (clone_state, clone_task_id, clone_run_id): (String, Uuid, Uuid) = sqlx::query_as(
            "SELECT state,task_id,run_id
               FROM company_vcs_broker_workspace_clones
              WHERE company_id=$1 AND clone_workspace_slug=$2",
        )
        .bind(company_id)
        .bind(branch_workspace_slug)
        .fetch_one(&pool)
        .await
        .expect("governed branch clone");
        assert_eq!(clone_state, "created");
        assert_eq!(clone_task_id, *branch_task_id);
        assert_eq!(clone_run_id, *branch_run_id);
        assert_eq!(
            std::fs::read_to_string(published_root.join(branch_workspace_slug).join("seed.txt"))
                .expect("branch workspace content"),
            "prepared branch\n"
        );
        let workspace_path = std::fs::canonicalize(published_root.join(branch_workspace_slug))
            .expect("branch workspace path");
        assert!(workspace_path.is_dir());
        assert!(!workspace_path.join(".cross-branch-write").exists());
        assert_eq!(branch_ids[index], prepared.fork.branch_ids[index]);
    }
    assert_ne!(branch_workspace_slugs[0], branch_workspace_slugs[1]);
    let first_workspace_path =
        std::fs::canonicalize(published_root.join(&branch_workspace_slugs[0]))
            .expect("first branch workspace path");
    let second_workspace_path =
        std::fs::canonicalize(published_root.join(&branch_workspace_slugs[1]))
            .expect("second branch workspace path");
    assert_ne!(first_workspace_path, second_workspace_path);
    assert!(!first_workspace_path.starts_with(&second_workspace_path));
    assert!(!second_workspace_path.starts_with(&first_workspace_path));

    for (index, (branch_task_id, branch_run_id)) in branch_task_ids
        .iter()
        .zip(branch_run_ids.iter())
        .enumerate()
    {
        let terminal_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='run_fork_branch_execution_terminal' AND subject_id=$2 AND payload->>'run_id'=$3",
        )
        .bind(company_id)
        .bind(branch_ids[index].to_string())
        .bind(branch_run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("branch terminal receipt count");
        assert_eq!(terminal_receipts, 1);
        assert_ne!(branch_task_id, &parent_task);
    }

    for (index, (branch_task_id, branch_run_id)) in branch_task_ids
        .iter()
        .zip(branch_run_ids.iter())
        .enumerate()
    {
        let amount = if index == 0 { "0.1100" } else { "0.2200" };
        sqlx::query(
            "INSERT INTO spend_events(
                 company_id,task_id,run_id,run_fork_branch_id,budget_scope,
                 kind,amount,unit,meta)
             SELECT $1,$2,$3,$4,budget_scope,'llm_output_tokens',$5::numeric,'usd','{}'::jsonb
               FROM company_os_run_fork_branches
              WHERE company_id=$1 AND id=$4",
        )
        .bind(company_id)
        .bind(branch_task_id)
        .bind(branch_run_id)
        .bind(branch_ids[index])
        .bind(amount)
        .execute(&pool)
        .await
        .expect("branch spend evidence");
    }
    let spend_evidence: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT company_flywheel_choice_run_fork_spend_evidence($1,$2)")
            .bind(company_id)
            .bind(prepared.fork.fork_id)
            .fetch_one(&pool)
            .await
            .expect("branch spend evidence summary");
    let spend_evidence = spend_evidence.0.as_array().expect("spend evidence array");
    assert_eq!(spend_evidence.len(), branch_ids.len());
    // `company_flywheel_choice_run_fork_spend_evidence` orders by
    // `(branch.created_at, branch.id)`. Both branches are created in one
    // statement and therefore share `created_at`, so the tiebreak is a random
    // UUID: the array order is stable for a given fork but bears no relation to
    // the fork's declared branch order. Match each branch's evidence by id
    // rather than by position.
    for (index, branch_id) in branch_ids.iter().enumerate() {
        let evidence = spend_evidence
            .iter()
            .find(|entry| entry["branchId"] == json!(branch_id))
            .unwrap_or_else(|| {
                panic!("no spend evidence for branch {branch_id}: {spend_evidence:?}")
            });
        assert_eq!(
            evidence["runId"],
            json!(branch_run_ids[index]),
            "spend evidence runId for branch {branch_id}: {evidence}"
        );
        assert_eq!(evidence["known"], json!(true), "{evidence}");
        assert_eq!(evidence["eventCount"], json!(1), "{evidence}");
        assert!(evidence["totalAmount"].is_number(), "{evidence}");
    }

    // The Gate demands each branch task be terminal *on the exact child run*
    // (`tasks.terminal_run_id = branch.branch_run_id`). Report the real binding
    // if it is not, so the refusal names the mismatch instead of arriving as a
    // generic "gate selection refused".
    for (index, branch_run_id) in branch_run_ids.iter().enumerate() {
        let binding: (String, Option<Uuid>, Option<i64>) = sqlx::query_as(
            "SELECT task.state, task.terminal_run_id, task.terminal_generation
               FROM tasks task
              WHERE task.company_id=$1 AND task.id=$2",
        )
        .bind(company_id)
        .bind(branch_task_ids[index])
        .fetch_one(&pool)
        .await
        .expect("branch task terminal binding");
        assert!(
            matches!(binding.0.as_str(), "done" | "closed") && binding.1 == Some(*branch_run_id),
            "branch {index} task not terminal on its exact child run: \
             state={:?} terminal_run_id={:?} terminal_generation={:?} expected_run={}",
            binding.0,
            binding.1,
            binding.2,
            branch_run_id
        );
    }
    let selection = super::super::run_fork::select_winner_authenticated(
        &pool,
        company_id,
        prepared.fork.fork_id,
        branch_ids[0],
        owner_token,
        "a-primary won on settled execution, isolated workspace, and branch spend evidence",
    )
    .await
    .expect("authenticated Gate selection");
    assert_eq!(selection.winner_branch_id, branch_ids[0]);
    assert_eq!(selection.archived_branch_ids, vec![branch_ids[1]]);

    let (winner_branch_id, selection_rationale): (Uuid, String) = sqlx::query_as(
        "SELECT winner_branch_id,selection_rationale
           FROM company_os_run_forks
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(prepared.fork.fork_id)
    .fetch_one(&pool)
    .await
    .expect("selected fork");
    assert_eq!(winner_branch_id, branch_ids[0]);
    assert!(selection_rationale.contains("settled execution"));
    for (index, branch_id) in branch_ids.iter().enumerate() {
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_os_run_fork_branches WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(branch_id)
        .fetch_one(&pool)
        .await
        .expect("selected branch state");
        assert_eq!(state, if index == 0 { "won" } else { "archived" });
        let retained: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_os_run_fork_branches WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(branch_id)
        .fetch_one(&pool)
        .await
        .expect("retained branch row");
        assert_eq!(retained, 1, "losing branches are archived, never deleted");
    }
    let (receipt_action, receipt_payload): (String, sqlx::types::Json<Value>) = sqlx::query_as(
        "SELECT action,payload FROM governance_events
          WHERE company_id=$1 AND action='run_fork_selected'
            AND subject_type='run_fork' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(prepared.fork.fork_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("Gate selection receipt");
    assert_eq!(receipt_action, "run_fork_selected");
    assert_eq!(receipt_payload.0["winnerBranchId"], json!(branch_ids[0]));
    assert_eq!(receipt_payload.0["rationale"], json!(selection_rationale));
    assert_eq!(
        receipt_payload.0["archivedBranchIds"],
        json!([branch_ids[1]])
    );
    assert!(receipt_payload.0["branchEvidenceDigest"]
        .as_str()
        .is_some_and(|digest| digest.len() == 64));
    assert!(receipt_payload.0["spendEvidenceDigest"]
        .as_str()
        .is_some_and(|digest| digest.len() == 64));

    let branch_task_id = branch_task_ids[0];
    let branch_run_id = branch_run_ids[0];

    // The branch run is the successor generation. Seed its exact successor
    // frame through the append-only frame projection boundary, then bind the
    // source checkpoint to it through the database-owned lineage function.
    let successor_frame_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO company_workflow_frames(
               id,company_id,workflow_run_id,workflow_task_id,
               workflow_definition_id,workflow_definition_version_id,
               definition_version,definition_hash,node_id,node_kind,node_order,
               attempt,status,start_event_seq,end_event_seq,finished_at
           ) VALUES($1,$2,$3,$4,$5,$6,1,$7,'delivery','sequence',0,2,
                    'succeeded',1,2,clock_timestamp())"#,
    )
    .bind(successor_frame_id)
    .bind(company_id)
    .bind(branch_run_id)
    .bind(branch_task_id)
    .bind(definition_id)
    .bind(version_id)
    .bind(&definition_hash)
    .execute(&pool)
    .await
    .expect("successor frame");
    let mut lineage_tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .expect("lineage tenant transaction");
    let lineage: sqlx::types::Json<Value> =
        sqlx::query_scalar("SELECT company_workflow_frame_bind_successor($1,$2,$3,$4,$5,$6,$7)")
            .bind(company_id)
            .bind(source_frame_id)
            .bind(successor_frame_id)
            .bind(source_checkpoint_id)
            .bind(2_i64)
            .bind(1_i64)
            .bind("owner")
            .fetch_one(&mut *lineage_tx)
            .await
            .expect("successor frame lineage");
    lineage_tx.commit().await.expect("lineage commit");
    assert_eq!(lineage.0["created"], json!(true));
    let lineage_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_frame_successor_lineage WHERE company_id=$1 AND source_frame_id=$2 AND successor_frame_id=$3",
    )
    .bind(company_id)
    .bind(source_frame_id)
    .bind(successor_frame_id)
    .fetch_one(&pool)
    .await
    .expect("lineage row");
    assert_eq!(lineage_count, 1);
}

async fn branch_workspace_slug(pool: &PgPool, company_id: Uuid, branch_id: Uuid) -> String {
    sqlx::query_scalar(
        "SELECT workspace_slug FROM company_os_run_fork_branches WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(branch_id)
    .fetch_one(pool)
    .await
    .expect("branch workspace slug")
}

// Worker completion includes terminal reconciliation and environment cleanup.
// Assert after joining it instead of racing those operations with a polling deadline.
async fn assert_successful_run_and_released_environment(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) {
    let state: Option<(String, String)> = sqlx::query_as(
        "SELECT run.status, lease.state
           FROM agent_runs run
           JOIN company_worker_environment_leases lease
             ON lease.company_id=run.company_id AND lease.run_id=run.id
          WHERE run.company_id=$1 AND run.id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await
    .expect("final branch run and worker environment status");
    assert_eq!(
        state,
        Some(("success".to_owned(), "released".to_owned())),
        "joined prepared branch worker must settle and release its environment: {run_id}"
    );
}

/// A parked run is live work. If `deferred` ever starts stamping `finished_at`
/// it would be recorded as finished and could reach terminal settlement — the
/// exact failure that made reusing `waiting` unsafe and forced a new status.
#[test]
fn deferred_is_live_work_and_never_stamps_finished_at() {
    use super::super::http_worker::run_status_is_finished;

    assert!(!run_status_is_finished("deferred"));
    assert!(!run_status_is_finished("running"));
    assert!(!run_status_is_finished("settlement_pending"));

    // The terminal set is unchanged: `waiting` remains a terminal handoff.
    assert!(run_status_is_finished("waiting"));
    assert!(run_status_is_finished("success"));
    assert!(run_status_is_finished("error"));
}

/// The snapshot normalizer must admit `deferred`, since the database check
/// constraint now does; otherwise a parked run could not be projected at all.
#[test]
fn the_snapshot_normalizer_admits_deferred() {
    use super::super::http_worker::normalize_task_run_status;

    assert_eq!(normalize_task_run_status("deferred"), Ok("deferred"));
    assert!(normalize_task_run_status("nonsense").is_err());
}

/// End-to-end integration of the subagent spawn ledger with the CANONICAL
/// worker admission transaction (bead hsm-subagent-dispatch-route-k00s):
/// prepare -> claim-for-worker -> real admission -> in-tx bind, against the
/// real admission SQL rather than a mocked seam.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn subagent_dispatch_binds_spawn_in_the_canonical_admission_transaction(pool: PgPool) {
    let (company_id, parent_task_id) = seed_native_receipt_task(&pool, "subagent-dispatch").await;
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status)
         VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task_id)
    .fetch_one(&pool)
    .await
    .expect("parent run");

    let prepared = super::super::subagent_delegation::prepare_subagent_spawn(
        &pool,
        company_id,
        parent_run,
        super::super::subagent_delegation::SubagentRole::Scout,
        "survey the workspace and report entry points",
        "operator",
        None,
        &super::super::subagent_delegation::SubagentSpawnLimits::default(),
    )
    .await
    .expect("prepare spawn");

    let dispatch = super::super::subagent_delegation::claim_subagent_execution_for_worker(
        &pool,
        company_id,
        prepared.spawn_id,
        "operator",
    )
    .await
    .expect("claim for worker");
    assert_eq!(dispatch.child_task_id, prepared.child_task_id);

    let admission = begin_native_worker_dispatch_for_subagent_test(
        &pool,
        company_id,
        &dispatch,
        super::super::worker_lane::WorkerLane::Lite,
    )
    .await
    .expect("canonical admission with subagent context");
    let identity = admission.identity();
    assert_eq!(identity.run_id, dispatch.run_id);
    assert_eq!(identity.dispatch_generation, dispatch.dispatch_generation);

    let (state, child_run_id): (String, Option<Uuid>) = sqlx::query_as(
        "SELECT state, child_run_id FROM company_os_subagent_spawns
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(prepared.spawn_id)
    .fetch_one(&pool)
    .await
    .expect("spawn row");
    assert_eq!(state, "bound");
    assert_eq!(child_run_id, Some(dispatch.run_id));

    let run_meta_generation: Option<String> =
        sqlx::query_scalar("SELECT meta->>'dispatch_generation' FROM agent_runs WHERE id=$1")
            .bind(dispatch.run_id)
            .fetch_one(&pool)
            .await
            .expect("run meta");
    assert_eq!(
        run_meta_generation.as_deref(),
        Some(dispatch.dispatch_generation.to_string().as_str())
    );

    let bound_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events
          WHERE company_id=$1 AND action='subagent_run_bound' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(prepared.spawn_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("bound events");
    assert_eq!(bound_events, 1);
}

#[test]
fn dispatch_refusal_reason_reads_code_then_error_key() {
    assert_eq!(
        dispatch_refusal_reason(&json!({"error":"human message","code":"machine_code"})),
        "machine_code"
    );
    assert_eq!(
        dispatch_refusal_reason(&json!({"error":"human_approval_required"})),
        "human_approval_required"
    );
    assert_eq!(
        dispatch_refusal_reason(&json!({"message":"no keys"})),
        "refused"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn dispatch_refusal_is_ledgered_as_task_event(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "dispatch-refusal-receipt").await;
    sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("pause task on human approval");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("refused-requester".to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["error"], "human_approval_required");

    let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events
          WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("load refusal receipts");
    assert_eq!(receipts.len(), 1, "one refused attempt, one receipt");
    let payload = &receipts[0].0;
    assert_eq!(payload["reason"], "human_approval_required");
    assert_eq!(payload["http_status"], 409);
    assert_eq!(payload["requested_actor"], "refused-requester");
    assert_eq!(payload["detail"]["error"], "human_approval_required");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_preflight_refusal_creates_no_run_and_is_ledgered(pool: PgPool) {
    let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let env_keys = ["HSM_VENDOR_CLI_SHIM_CMD", "HSM_VENDOR_CLI_EXEC_ALLOWLIST"];
    let previous_env: Vec<_> = env_keys
        .iter()
        .map(|key| ((*key).to_string(), std::env::var_os(key)))
        .collect();
    struct RestoreEnv(Vec<(String, Option<std::ffi::OsString>)>);
    impl Drop for RestoreEnv {
        fn drop(&mut self) {
            for (key, value) in self.0.drain(..) {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
    let _restore_env = RestoreEnv(previous_env);
    std::env::set_var(
        "HSM_VENDOR_CLI_SHIM_CMD",
        "/definitely/missing/company-os-vendor-cli-shim",
    );
    std::env::set_var(
        "HSM_VENDOR_CLI_EXEC_ALLOWLIST",
        "/definitely/missing/company-os-vendor-cli-shim",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-preflight-refusal-receipt").await;
    seed_human_owner(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'preflight-worker','worker','active')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed preflight worker");
    let host_model_binding = super::super::host_model_binding::HostModelBinding::host_selected(
        super::super::host_model_binding::SOURCE_CODEX_HOST,
        "codex",
        "gpt-5.6-luna",
        "sha256:native-preflight-refusal-test",
    )
    .expect("valid Codex host binding");
    let authority = run_authority::RunAuthority::console(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("preflight-worker".to_string()),
            backend: Some("vendor_cli:codex".to_string()),
            host_model_binding: Some(
                serde_json::to_value(host_model_binding).expect("serialize host binding"),
            ),
            prompt: Some("extract the decision ledger".to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
        test_worker_turn_context("preflight-worker", "principal-token:preflight"),
        None,
    );
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .expect_err("invalid native host must be refused before admission");

    assert_eq!(status, StatusCode::FAILED_DEPENDENCY);
    assert_eq!(body.0["code"], "native_execution_preflight_failed");
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("count preflight runs");
    assert_eq!(runs, 0, "failed preflight must not admit a durable run");
    let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events
          WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("load native preflight refusal receipt");
    assert_eq!(receipts.len(), 1, "one preflight refusal, one receipt");
    assert_eq!(receipts[0].0["reason"], "native_execution_preflight_failed");
    assert_eq!(receipts[0].0["http_status"], 424);
}

/// A directive that passes the spawn boundary's brief check, so tests reach
/// the refusal they are about.
const STRUCTURED_SPAWN_DIRECTIVE: &str = "Probe the refusal ledger for this parent run.\n\
     Scope: governance_events for the parent run only.\n\
     Done when: you report whether a refusal receipt exists.\n\
     Do not: write anything.";

/// An unstructured directive is refused at the spawn boundary before any
/// ledger work, and the refusal is receipted like every other spawn 4xx.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unstructured_subagent_directive_is_refused_and_receipted(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "subagent-directive-refusal").await;
    let parent_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,meta,external_system)
           VALUES($1,$2,'running','{"task_lifecycle_authority":"none"}'::jsonb,'spawn-refusal-test')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed running parent run");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "spawn-refusal-requester".to_string(),
        platform_authority: false,
    };

    let (status, body) = post_spawn_subagent(
        State(state),
        Path((company_id, parent_run_id)),
        HeaderMap::new(),
        Extension(admission),
        Json(SpawnSubagentBody {
            role: "scout".to_string(),
            directive: "Look through the refusal ledger for this parent run and tell me \
                        anything that seems off about it."
                .to_string(),
            spawn_key: None,
            approval_event_id: None,
            confirm: false,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body.0["error"], "subagent_directive_unstructured");
    assert!(
        body.0["message"]
            .as_str()
            .is_some_and(|message| message.contains("Done when")),
        "the refusal names what is missing: {}",
        body.0
    );

    let payload: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT payload FROM governance_events \
          WHERE company_id=$1 AND action='subagent_spawn_refused' \
            AND subject_type='agent_run' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(parent_run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("refusal must be ledgered, not just returned to the caller");
    assert_eq!(payload.0["reason"], "subagent_directive_unstructured");
    assert_eq!(payload.0["http_status"], 400);
    let spawns: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_os_subagent_spawns WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count spawns");
    assert_eq!(spawns, 0, "a refused directive leaves no ledger row");
}

/// hsm-refusal-receipts-g3ki: a 4xx from the subagent spawn surface must land
/// a `subagent_spawn_refused` governance event anchored on the parent run.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn ungranted_subagent_spawn_is_refused_and_receipted(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "subagent-spawn-refusal").await;
    let parent_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,meta,external_system)
           VALUES($1,$2,'running','{"task_lifecycle_authority":"none"}'::jsonb,'spawn-refusal-test')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed running parent run without a subagent ceiling");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "spawn-refusal-requester".to_string(),
        platform_authority: false,
    };

    let (status, body) = post_spawn_subagent(
        State(state),
        Path((company_id, parent_run_id)),
        HeaderMap::new(),
        Extension(admission),
        Json(SpawnSubagentBody {
            role: "scout".to_string(),
            directive: STRUCTURED_SPAWN_DIRECTIVE.to_string(),
            spawn_key: None,
            approval_event_id: None,
            confirm: false,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body.0["error"], "subagent_capability_not_granted");

    let (actor, payload): (String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT actor,payload FROM governance_events \
          WHERE company_id=$1 AND action='subagent_spawn_refused' \
            AND subject_type='agent_run' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(parent_run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("refusal must be ledgered, not just returned to the caller");
    assert_eq!(actor, "spawn-refusal-requester");
    assert_eq!(payload.0["reason"], "subagent_capability_not_granted");
    assert_eq!(payload.0["http_status"], 403);
}

/// hsm-refusal-receipts-g3ki: the execute half of the subagent surface has its
/// own receipt boundary — a 4xx must land `subagent_execute_refused`.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unknown_subagent_execution_is_refused_and_receipted(pool: PgPool) {
    let (company_id, _task_id) = seed_native_receipt_task(&pool, "subagent-execute-refusal").await;
    let spawn_id = Uuid::new_v4();
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "execute-refusal-requester".to_string(),
        platform_authority: false,
    };

    let (status, body) = post_execute_subagent_spawn(
        State(state),
        Path((company_id, spawn_id)),
        HeaderMap::new(),
        Extension(admission),
        Json(ExecuteTaskWorkerBody::default()),
    )
    .await
    .unwrap_err();
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body.0["error"], "subagent spawn not found");

    let (actor, payload): (String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT actor,payload FROM governance_events \
          WHERE company_id=$1 AND action='subagent_execute_refused' \
            AND subject_type='subagent_spawn' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(spawn_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("refusal must be ledgered, not just returned to the caller");
    assert_eq!(actor, "execute-refusal-requester");
    assert_eq!(payload.0["reason"], "subagent spawn not found");
    assert_eq!(payload.0["http_status"], 404);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn dispatch_refusal_receipt_records_machine_code_for_code_shaped_bodies(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "dispatch-refusal-receipt-code-shape").await;
    seed_human_owner(&pool, company_id).await;
    let id_interpretation: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status) VALUES($1,'code-shape-target','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed UUID identity");
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .execute(&pool)
        .await
        .expect("seed UUID-shaped name identity");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some(id_interpretation.to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, _body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);

    let reasons: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events
          WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("load refusal receipts");
    assert_eq!(reasons.len(), 1);
    assert_eq!(
        reasons[0].0["reason"], "active_agent_identity_required",
        "code-shaped bodies must ledger the machine code, not the prose error"
    );
}

#[test]
fn default_review_iterations_enables_verifier_for_consequential_native_work() {
    for risk in ["medium", "high", "critical", " HIGH ", "Medium"] {
        assert_eq!(
            default_review_iterations(None, Some(risk), true, false, false),
            1,
            "risk {risk:?} on the native backend must default to one reviewer cycle"
        );
    }
}

#[test]
fn default_review_iterations_stays_off_for_low_unset_or_unknown_risk() {
    for risk in [Some("low"), None, Some("urgent"), Some(""), Some("  ")] {
        assert_eq!(
            default_review_iterations(None, risk, true, false, false),
            0,
            "risk {risk:?} must not turn the verifier on"
        );
    }
}

#[test]
fn default_review_iterations_honours_explicit_values() {
    assert_eq!(
        default_review_iterations(Some(0), Some("critical"), true, false, false),
        0,
        "an explicit Some(0) opts out of the default"
    );
    assert_eq!(
        default_review_iterations(Some(3), Some("low"), true, false, false),
        3,
        "an explicit count is kept regardless of risk"
    );
    assert_eq!(
        default_review_iterations(Some(9), None, true, false, false),
        5,
        "an explicit count is capped at 5"
    );
}

#[test]
fn default_review_iterations_withheld_when_it_cannot_be_honoured() {
    assert_eq!(
        default_review_iterations(None, Some("high"), false, false, false),
        0,
        "a non-native backend cannot host the reviewer, so no default is applied"
    );
    assert_eq!(
        default_review_iterations(None, Some("high"), true, true, false),
        0,
        "prepared-knowledge runs are validated to zero Ralph iterations"
    );
    assert_eq!(
        default_review_iterations(None, Some("high"), true, false, true),
        0,
        "trace-skill-candidate runs are validated to zero Ralph iterations"
    );
}
