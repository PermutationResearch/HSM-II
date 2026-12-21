use super::*;

use axum::extract::Query;
use sqlx::PgPool;

mod composition;

struct WorkflowServiceFixture {
    company_id: Uuid,
    gate_task_id: Uuid,
    root_task_id: Uuid,
    root_run_id: Uuid,
    version_id: Uuid,
    producer_id: Uuid,
    reviewer_id: Uuid,
    operator_headers: HeaderMap,
    operator_admission: super::super::http_api::VerifiedMutationAdmission,
    approver_headers: HeaderMap,
    approver_admission: super::super::http_api::VerifiedMutationAdmission,
}

#[test]
fn workflow_decision_envelope_binds_revision_channel_choice_and_all_digests() {
    let task_id = Uuid::new_v4();
    let frame_id = Uuid::new_v4();
    let envelope =
        build_workflow_decision_envelope(task_id, frame_id, "ship", "dri", "before release", None);
    let digests = envelope["digests"].clone();
    let body = ApprovalDecisionBody {
        decision: "approved".into(),
        reason: None,
        request_digest: digests["request"].as_str().map(str::to_owned),
        presentation_digest: digests["presentation"].as_str().map(str::to_owned),
        subject_digest: digests["subject"].as_str().map(str::to_owned),
        presentation_revision: Some(1),
        source_channel: Some(DECISION_CHANNEL_DESKTOP.into()),
        idempotency_key: Some("desktop-decision-1".into()),
    };
    let binding =
        verify_decision_envelope(&body, &json!({"decision_envelope":envelope}), "approved")
            .expect("valid digested envelope")
            .expect("decision binding");
    assert_eq!(binding["source_channel"], DECISION_CHANNEL_DESKTOP);

    let mut tampered = body;
    tampered.presentation_digest = Some("tampered".into());
    let request_payload = json!({"decision_envelope": build_workflow_decision_envelope(
        task_id, frame_id, "ship", "dri", "before release", None
    )});
    assert!(verify_decision_envelope(&tampered, &request_payload, "approved").is_err());

    let unbound = ApprovalDecisionBody {
        decision: "approved".into(),
        ..Default::default()
    };
    assert!(
        verify_decision_envelope(&unbound, &request_payload, "approved").is_err(),
        "a digested decision envelope must never accept an unbound legacy submission"
    );
}

fn bound_approval_body(
    envelope: &Value,
    decision: &str,
    idempotency_key: &str,
) -> ApprovalDecisionBody {
    let digests = &envelope["digests"];
    ApprovalDecisionBody {
        decision: decision.into(),
        reason: None,
        request_digest: digests["request"].as_str().map(str::to_owned),
        presentation_digest: digests["presentation"].as_str().map(str::to_owned),
        subject_digest: digests["subject"].as_str().map(str::to_owned),
        presentation_revision: envelope["presentation_revision"].as_i64(),
        source_channel: Some(DECISION_CHANNEL_DESKTOP.into()),
        idempotency_key: Some(idempotency_key.into()),
    }
}

async fn seed_task_scope_admission(
    pool: &PgPool,
    company_id: Uuid,
    name: &str,
    role: &str,
) -> (
    HeaderMap,
    super::super::http_api::VerifiedMutationAdmission,
    Uuid,
) {
    let principal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,$2,$3,'active')
           ON CONFLICT(company_id,name)
           DO UPDATE SET role=EXCLUDED.role,status='active'
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap();
    let raw = format!("hsmp_workflow_{name}_{company_id}");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,created_by,principal_kind,principal_id
           ) VALUES($1,$2,$3,'test','company_agent',$4)
           ON CONFLICT(token_hash) DO NOTHING"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(super::super::work_package_governance::hash_principal_token(
        &raw,
    ))
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    let grantor_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,'workflow-delegation-root','owner','active')
           ON CONFLICT(company_id,name)
           DO UPDATE SET role='owner',status='active'
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations(
               company_id,grantor,grantee,action_scope,expires_at,
               grantor_kind,grantor_id,grantee_kind,grantee_id
           ) VALUES(
               $1,'workflow-delegation-root',$2,$3,now()+interval '1 hour',
               'company_agent',$4,'company_agent',$5
           )
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(super::super::work_package_governance::SCOPE_TASKS)
    .bind(grantor_id)
    .bind(principal_id)
    .execute(pool)
    .await
    .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        raw.parse().unwrap(),
    );
    (
        headers,
        super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: name.to_owned(),
            platform_authority: false,
        },
        principal_id,
    )
}

async fn seed_human_approval_admission(
    pool: &PgPool,
    company_id: Uuid,
    actor: &str,
) -> (HeaderMap, super::super::http_api::VerifiedMutationAdmission) {
    let authority = super::super::tool_call_approvals::seed_test_human_decision_authority(
        pool, company_id, actor, "owner",
    )
    .await;
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        authority.principal_token.parse().unwrap(),
    );
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: authority.actor,
        platform_authority: false,
    };
    (headers, admission)
}

async fn seed_service_fixture(pool: &PgPool) -> WorkflowServiceFixture {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('workflow-service-restart','Workflow service restart') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let gate_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Release gate','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let (operator_headers, operator_admission) =
        seed_human_approval_admission(pool, company_id, "operator-a").await;
    let (approver_headers, approver_admission) =
        seed_human_approval_admission(pool, company_id, "approver-a").await;
    let producer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'producer-a','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let reviewer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'reviewer','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let source = format!(
        r#"---
name: Implement reviewed sequential baseline
version: 1
---

```hsm-workflow
<Sequence id="delivery">
  <Task id="implement" profile="auto" capabilities="code,tests" />
  <Review id="review" profile="reviewer" independent="true" capabilities="review" />
  <Approval id="ship" authority="dri" />
  <Wait id="release" predicate="task_reaches_state:{gate_task_id}:done" />
</Sequence>
```
"#
    );
    let compiled = compile_workflow_markdown(&source).unwrap();
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,'implement-reviewed-sequential-proof','test') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_definition_versions(
               company_id,definition_id,version,source_text,source_hash,
               definition_hash,compiled_ir,created_by
           ) VALUES($1,$2,1,$3,$4,$5,$6,'test') RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(&source)
    .bind(format!("sha256:{}", "d".repeat(64)))
    .bind(compiled.content_hash())
    .bind(SqlxJson(
        serde_json::to_value(compiled.definition()).unwrap(),
    ))
    .fetch_one(pool)
    .await
    .unwrap();
    let root_task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,display_number,owner_persona,capability_refs
           ) VALUES($1,'Implement reviewed root','in_progress',2,'approver-a',$2)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!([{
        "kind": "workflow_definition",
        "workflow_definition_version_id": version_id,
        "content_hash": compiled.content_hash(),
    }])))
    .fetch_one(pool)
    .await
    .unwrap();
    let root_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(root_task_id)
    .fetch_one(pool)
    .await
    .unwrap();
    WorkflowServiceFixture {
        company_id,
        gate_task_id,
        root_task_id,
        root_run_id,
        version_id,
        producer_id,
        reviewer_id,
        operator_headers,
        operator_admission,
        approver_headers,
        approver_admission,
    }
}

async fn admit_from_fresh_service(pool: &PgPool, fixture: &WorkflowServiceFixture) -> Value {
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-workflow-service-restart"),
        Some(pool.clone()),
    );
    admit_next(
        State(state),
        Path((fixture.company_id, fixture.root_run_id)),
        fixture.operator_headers.clone(),
        Extension(fixture.operator_admission.clone()),
        Json(AdmitNextBody {
            workflow_definition_version_id: fixture.version_id,
            input_digest: None,
            deadline_seconds: Some(60),
        }),
    )
    .await
    .unwrap()
    .0
}

async fn settle_child_run(
    pool: &PgPool,
    fixture: &WorkflowServiceFixture,
    task_id: Uuid,
    agent_id: Uuid,
    spend: Option<&str>,
) -> Uuid {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(fixture.company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,company_agent_id,status,external_system,finished_at
           ) VALUES($1,$2,$3,'success','hsm',clock_timestamp()) RETURNING id"#,
    )
    .bind(fixture.company_id)
    .bind(task_id)
    .bind(agent_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    if let Some(amount) = spend {
        sqlx::query(
            r#"INSERT INTO spend_events(
                   company_id,task_id,run_id,company_agent_id,kind,amount,unit
               ) VALUES($1,$2,$3,$4,'llm_output_tokens',$5::numeric,'usd')"#,
        )
        .bind(fixture.company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(agent_id)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(fixture.company_id)
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    run_id
}

async fn satisfy_condition(pool: &PgPool, fixture: &WorkflowServiceFixture, condition_id: Uuid) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(fixture.company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let due = super::super::wait_poller::due_conditions_tx(
        &mut tx,
        chrono::Utc::now() + chrono::Duration::seconds(1),
        20,
    )
    .await
    .unwrap()
    .into_iter()
    .find(|due| due.id == condition_id)
    .unwrap();
    let verdict = super::super::wait_poller::evaluate_condition_tx(&mut tx, &due)
        .await
        .unwrap();
    assert_eq!(
        verdict,
        company_os_core::wait_condition::PredicateVerdict::Satisfied
    );
    let decision =
        super::super::wait_poller::apply_verdict_tx(&mut tx, &due, &verdict, chrono::Utc::now())
            .await
            .unwrap();
    assert_eq!(
        decision,
        company_os_core::wait_condition::WaitDecision::Resume,
        "a satisfied workflow condition must re-admit its exact run generation"
    );
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn sequential_service_survives_restarts_and_hands_terminality_back_to_the_worker_lane(
    pool: PgPool,
) {
    let fixture = seed_service_fixture(&pool).await;

    let implement = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(implement["node"]["nodeId"], "implement");
    assert_eq!(implement["progress"]["worker_capacity_released"], true);
    let admission_receipt: (String, SqlxJson<Value>) = sqlx::query_as(
        r#"SELECT actor,payload FROM governance_events
           WHERE company_id=$1 AND action='workflow_frame_admit_next'
             AND subject_type='agent_run' AND subject_id=$2
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("admit-next governance receipt");
    assert_eq!(admission_receipt.0, "operator-a");
    assert_eq!(
        admission_receipt.1 .0["schema"],
        "hsm.company_os.workflow_frame_admit_next.v1"
    );
    assert_eq!(admission_receipt.1 .0["decision"], "admit_first_attempt");
    let implement_frame = implement["admission"]["frame"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let implement_task =
        Uuid::parse_str(implement["progress"]["node_task_id"].as_str().unwrap()).unwrap();
    let implement_condition =
        Uuid::parse_str(implement["progress"]["wait_condition_id"].as_str().unwrap()).unwrap();

    let after_restart = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(after_restart["decision"], "resume_existing");
    assert_eq!(after_restart["admission"]["frame"]["id"], implement_frame);
    let frame_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_workflow_frames WHERE workflow_run_id=$1")
            .bind(fixture.root_run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(frame_count, 1, "restart must not duplicate an active frame");

    settle_child_run(
        &pool,
        &fixture,
        implement_task,
        fixture.producer_id,
        Some("2.5000"),
    )
    .await;
    satisfy_condition(&pool, &fixture, implement_condition).await;
    let implement_done = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(implement_done["progress"]["state"], "succeeded");
    assert_eq!(implement_done["progress"]["spend_by_unit"]["usd"], "2.5000");

    let review = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(review["node"]["nodeId"], "review");
    let review_task =
        Uuid::parse_str(review["progress"]["node_task_id"].as_str().unwrap()).unwrap();
    let review_condition =
        Uuid::parse_str(review["progress"]["wait_condition_id"].as_str().unwrap()).unwrap();
    settle_child_run(&pool, &fixture, review_task, fixture.reviewer_id, None).await;
    satisfy_condition(&pool, &fixture, review_condition).await;
    let review_done = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(review_done["progress"]["state"], "succeeded");

    let approval = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(approval["node"]["nodeId"], "ship");
    let approval_id = Uuid::parse_str(
        approval["progress"]["approval_request_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let approval_condition =
        Uuid::parse_str(approval["progress"]["wait_condition_id"].as_str().unwrap()).unwrap();
    let request_payload: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT request_payload FROM company_approval_requests WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let decision_envelope = &request_payload.0["decision_envelope"];
    let approval_body = bound_approval_body(
        decision_envelope,
        "approved",
        "workflow-service-restart-approved",
    );
    let denied_state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-workflow-service-restart-denied"),
        Some(pool.clone()),
    );
    let denied = decide_approval(
        State(denied_state),
        Path((fixture.company_id, approval_id)),
        fixture.operator_headers.clone(),
        Extension(fixture.operator_admission.clone()),
        Json(bound_approval_body(
            decision_envelope,
            "approved",
            "workflow-service-restart-denied",
        )),
    )
    .await
    .unwrap_err();
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
    assert_eq!(denied.1 .0["error"], "separate_verifier_required");

    let approver_state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-workflow-service-restart-approved"),
        Some(pool.clone()),
    );
    let approved = decide_approval(
        State(approver_state),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(approval_body),
    )
    .await
    .unwrap();
    assert_eq!(approved.0["status"], "approved");
    let replay = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-service-restart-replay"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(bound_approval_body(
            decision_envelope,
            "approved",
            "workflow-service-restart-approved",
        )),
    )
    .await
    .unwrap();
    assert_eq!(replay.0["idempotent_replay"], true);
    let decision_receipt_count: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM governance_events
           WHERE company_id=$1 AND action='workflow_approval_decided'
             AND subject_type='workflow_approval_request' AND subject_id=$2"#,
    )
    .bind(fixture.company_id)
    .bind(approval_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("approval governance receipt count");
    assert_eq!(
        decision_receipt_count, 1,
        "approval replay does not mint a second receipt"
    );

    let mut changed_payload = bound_approval_body(
        decision_envelope,
        "approved",
        "workflow-service-restart-approved",
    );
    changed_payload.reason = Some("changed after settlement".into());
    let conflict = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-service-restart-conflict"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(changed_payload),
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert_eq!(
        conflict.1 .0["code"],
        "workflow_approval_idempotency_conflict"
    );
    satisfy_condition(&pool, &fixture, approval_condition).await;
    let approval_done = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(approval_done["progress"]["state"], "succeeded");

    let wait = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(wait["node"]["nodeId"], "release");
    let wait_condition =
        Uuid::parse_str(wait["progress"]["wait_condition_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(fixture.company_id)
        .bind(fixture.gate_task_id)
        .execute(&pool)
        .await
        .unwrap();
    satisfy_condition(&pool, &fixture, wait_condition).await;
    let wait_done = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(wait_done["progress"]["state"], "succeeded");

    let complete = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(complete["decision"], "complete");
    assert_eq!(complete["complete"], true);
    assert_eq!(
        complete["terminal_handoff"]["owner"],
        "canonical_execution_lane"
    );
    assert_eq!(complete["terminal_handoff"]["run_status"], "running");
    assert_eq!(
        complete["terminal_handoff"]["next_legal_action"],
        "settle_root_run_via_canonical_execution_lane"
    );

    let settled_frames: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_workflow_frames
           WHERE workflow_run_id=$1 AND status='succeeded' AND attempt=1"#,
    )
    .bind(fixture.root_run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(settled_frames, 4);
    let root: (String, String) = sqlx::query_as(
        r#"SELECT run.status,task.state
           FROM agent_runs run
           JOIN tasks task ON task.company_id=run.company_id AND task.id=run.task_id
           WHERE run.id=$1 AND task.id=$2"#,
    )
    .bind(fixture.root_run_id)
    .bind(fixture.root_task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(root, ("running".into(), "in_progress".into()));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approval_inbox_is_company_scoped_bounded_and_never_exposes_raw_request_payload(
    pool: PgPool,
) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('approval-inbox-a','Approval inbox A') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('approval-inbox-b','Approval inbox B') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let bootstrap =
        super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
            .await
            .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        bootstrap["principal_token"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
    );

    let task_id = Uuid::new_v4();
    let frame_id = Uuid::new_v4();
    let envelope = build_workflow_decision_envelope(
        task_id,
        frame_id,
        "release",
        "dri",
        "before release",
        None,
    );
    let pending_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_approval_requests(
               company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
               request_payload,policy_reason,status,requested_by
           ) VALUES(
               $1,'workflow','high','workflow_node_decision','workflow_node','release',
               jsonb_build_object('authority','dri','when','before release',
                                  'decision_envelope',$2::jsonb,'private_secret','DO_NOT_LEAK'),
               'release requires DRI approval','pending','requester-a'
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(envelope.clone()))
    .fetch_one(&pool)
    .await
    .unwrap();
    let decided_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_approval_requests(
               company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
               request_payload,status,requested_by,decided_by,decided_at
           ) VALUES(
               $1,'workflow','medium','workflow_node_decision','workflow_node','deploy',
               jsonb_build_object('decision_receipt',jsonb_build_object(
                   'schema','hsm.company_os.workflow_decision_receipt.v1',
                   'decision','approved','decided_by','owner')),
               'approved','requester-b','owner',clock_timestamp()
           ) RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let legacy_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_approval_requests(
               company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
               request_payload,status
           ) VALUES($1,'connector','low','send','connector','legacy','{}','pending')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_approval_requests(
               company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
               request_payload,status
           ) VALUES($1,'workflow','critical','workflow_node_decision','workflow_node',
                    'foreign','{}','pending')"#,
    )
    .bind(other_company_id)
    .execute(&pool)
    .await
    .unwrap();

    let state = ConsoleState::new("/tmp/hsm-approval-inbox".into(), Some(pool));
    let response = list_approvals(
        State(state.clone()),
        Path(company_id),
        headers.clone(),
        Query(ApprovalListQuery {
            status: None,
            limit: Some(5000),
            offset: Some(0),
        }),
    )
    .await
    .expect("list approval inbox")
    .0;
    assert_eq!(response["schema"], "hsm.company_os.workflow_approvals.v1");
    assert_eq!(response["page"]["limit"], 200);
    let approvals = response["approvals"].as_array().unwrap();
    assert_eq!(
        approvals.len(),
        3,
        "foreign-company approval must be excluded"
    );
    let pending = approvals
        .iter()
        .find(|item| item["id"] == pending_id.to_string())
        .unwrap();
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["authority"], "dri");
    assert_eq!(pending["workflow"]["task_id"], task_id.to_string());
    assert_eq!(pending["workflow"]["frame_id"], frame_id.to_string());
    assert_eq!(pending["decision_contract"]["classification"], "verifiable");
    assert_eq!(pending["decision_contract"]["envelope"], envelope);
    assert!(!pending.to_string().contains("DO_NOT_LEAK"));

    let decided = approvals
        .iter()
        .find(|item| item["id"] == decided_id.to_string())
        .unwrap();
    assert_eq!(decided["decision_receipt"]["decision"], "approved");
    let legacy = approvals
        .iter()
        .find(|item| item["id"] == legacy_id.to_string())
        .unwrap();
    assert_eq!(
        legacy["decision_contract"]["classification"],
        "legacy_unverifiable"
    );

    let filtered = list_approvals(
        State(state),
        Path(company_id),
        headers,
        Query(ApprovalListQuery {
            status: Some("pending".into()),
            limit: Some(1),
            offset: Some(0),
        }),
    )
    .await
    .expect("filter approval inbox")
    .0;
    assert_eq!(filtered["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["page"]["limit"], 1);
}

#[test]
fn model_backed_agents_never_decide_a_workflow_approval() {
    let allowed = workflow_approval_authority_allowed;
    // DRI approvals fall back to owner/admin standing, which a human-backed
    // admin holds and a model-backed admin does not.
    assert!(!allowed(
        "dri",
        "model-admin",
        Some("approver-a"),
        Some("admin"),
        true
    ));
    assert!(allowed(
        "dri",
        "model-admin",
        Some("approver-a"),
        Some("admin"),
        false
    ));
    // An authority naming a privileged role, matched by role or by name.
    assert!(!allowed("admin", "model-admin", None, Some("admin"), true));
    assert!(allowed("admin", "model-admin", None, Some("admin"), false));
    assert!(!allowed("owner", "owner", None, Some("worker"), true));
    assert!(allowed("owner", "owner", None, Some("worker"), false));
    // Naming a model-backed agent explicitly, as the DRI or as the authority
    // itself, no longer lets it decide: decisions are human acts, as the
    // human-only-decider trigger on company_approval_requests enforces.
    assert!(!allowed(
        "dri",
        "model-dri",
        Some("Model-DRI"),
        Some("worker"),
        true
    ));
    assert!(!allowed(
        "release-bot",
        "release-bot",
        None,
        Some("worker"),
        true
    ));
    // The same named assignments still admit a human.
    assert!(allowed(
        "dri",
        "human-dri",
        Some("Human-DRI"),
        Some("worker"),
        false
    ));
    assert!(allowed(
        "release-manager",
        "release-manager",
        None,
        Some("worker"),
        false
    ));
    // A blank authority never matches an actor that has no active role.
    assert!(!allowed("", "anyone", None, None, false));
}

async fn advance_to_ship_approval(
    pool: &PgPool,
    fixture: &WorkflowServiceFixture,
) -> (Uuid, Value) {
    for (node, agent_id) in [
        ("implement", fixture.producer_id),
        ("review", fixture.reviewer_id),
    ] {
        let admitted = admit_from_fresh_service(pool, fixture).await;
        assert_eq!(admitted["node"]["nodeId"], node);
        let task_id =
            Uuid::parse_str(admitted["progress"]["node_task_id"].as_str().unwrap()).unwrap();
        let condition_id =
            Uuid::parse_str(admitted["progress"]["wait_condition_id"].as_str().unwrap()).unwrap();
        settle_child_run(pool, fixture, task_id, agent_id, None).await;
        satisfy_condition(pool, fixture, condition_id).await;
        let done = admit_from_fresh_service(pool, fixture).await;
        assert_eq!(done["progress"]["state"], "succeeded", "{node} settles");
    }
    let approval = admit_from_fresh_service(pool, fixture).await;
    assert_eq!(approval["node"]["nodeId"], "ship");
    let approval_id = Uuid::parse_str(
        approval["progress"]["approval_request_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let request_payload: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT request_payload FROM company_approval_requests WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(approval_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (approval_id, request_payload.0["decision_envelope"].clone())
}

async fn install_workflow_receipt_failure(pool: &PgPool) {
    sqlx::query(
        r#"CREATE FUNCTION public.workflow_success_receipt_test_abort()
           RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN
               IF NEW.action IN ('workflow_frame_admit_next','workflow_approval_decided')
                  AND NEW.actor IN ('operator-a','approver-a') THEN
                   RAISE EXCEPTION 'forced workflow success receipt failure';
               END IF;
               RETURN NEW;
           END
           $$"#,
    )
    .execute(pool)
    .await
    .expect("install workflow receipt failure trigger function");
    sqlx::query(
        r#"CREATE TRIGGER workflow_success_receipt_test_abort
           BEFORE INSERT ON governance_events_stored
           FOR EACH ROW EXECUTE FUNCTION public.workflow_success_receipt_test_abort()"#,
    )
    .execute(pool)
    .await
    .expect("install workflow receipt failure trigger");
}

async fn remove_workflow_receipt_failure(pool: &PgPool) {
    sqlx::query("DROP TRIGGER workflow_success_receipt_test_abort ON governance_events_stored")
        .execute(pool)
        .await
        .expect("remove workflow receipt failure trigger");
    sqlx::query("DROP FUNCTION public.workflow_success_receipt_test_abort()")
        .execute(pool)
        .await
        .expect("remove workflow receipt failure trigger function");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn admit_next_rejects_a_token_revoked_after_admission(pool: PgPool) {
    let fixture = seed_service_fixture(&pool).await;
    let revoked = sqlx::query(
        "UPDATE company_principal_tokens SET status='revoked' WHERE company_id=$1 AND principal='operator-a'",
    )
    .bind(fixture.company_id)
    .execute(&pool)
    .await
    .expect("revoke operator after admission");
    assert_eq!(revoked.rows_affected(), 1);

    let result = admit_next(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-revoked-admission"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, fixture.root_run_id)),
        fixture.operator_headers.clone(),
        Extension(fixture.operator_admission.clone()),
        Json(AdmitNextBody {
            workflow_definition_version_id: fixture.version_id,
            input_digest: None,
            deadline_seconds: Some(60),
        }),
    )
    .await
    .expect_err("admit-next must revalidate the token inside its transaction");
    assert_eq!(result.0, StatusCode::UNAUTHORIZED);

    let (frame_count, receipt_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_workflow_frames WHERE company_id=$1 AND workflow_run_id=$2),
             (SELECT count(*) FROM governance_events WHERE company_id=$1
                AND action='workflow_frame_admit_next' AND actor='operator-a'
                AND subject_id=$2::text)"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_run_id)
    .fetch_one(&pool)
    .await
    .expect("inspect revoked workflow admission");
    assert_eq!((frame_count, receipt_count), (0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn failed_admit_next_success_receipt_rolls_back_frame_and_lowered_task(pool: PgPool) {
    let fixture = seed_service_fixture(&pool).await;
    let task_count_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tasks WHERE company_id=$1")
            .bind(fixture.company_id)
            .fetch_one(&pool)
            .await
            .expect("count tasks before workflow admission");
    install_workflow_receipt_failure(&pool).await;

    let failed = admit_next(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-receipt-failure"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, fixture.root_run_id)),
        fixture.operator_headers.clone(),
        Extension(fixture.operator_admission.clone()),
        Json(AdmitNextBody {
            workflow_definition_version_id: fixture.version_id,
            input_digest: None,
            deadline_seconds: Some(60),
        }),
    )
    .await
    .expect_err("admit-next receipt failure aborts frame admission");
    assert_eq!(failed.0, StatusCode::INTERNAL_SERVER_ERROR);

    let (frame_count, task_count_after, receipt_count): (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_workflow_frames WHERE company_id=$1 AND workflow_run_id=$2),
             (SELECT count(*) FROM tasks WHERE company_id=$1),
             (SELECT count(*) FROM governance_events WHERE company_id=$1
                AND action='workflow_frame_admit_next' AND actor='operator-a'
                AND subject_id=$2::text)"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_run_id)
    .fetch_one(&pool)
    .await
    .expect("inspect rolled-back workflow admission");
    assert_eq!(frame_count, 0);
    assert_eq!(task_count_after, task_count_before);
    assert_eq!(receipt_count, 0);

    remove_workflow_receipt_failure(&pool).await;
    let admitted = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(admitted["decision"], "admit_first_attempt");
    let receipt_count: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM governance_events WHERE company_id=$1
           AND action='workflow_frame_admit_next' AND actor='operator-a'
           AND subject_id=$2"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("successful retry receipt");
    assert_eq!(receipt_count, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn approval_decision_rejects_a_token_revoked_after_admission(pool: PgPool) {
    let fixture = seed_service_fixture(&pool).await;
    let (approval_id, envelope) = advance_to_ship_approval(&pool, &fixture).await;
    let revoked = sqlx::query(
        "UPDATE company_principal_tokens SET status='revoked' WHERE company_id=$1 AND principal='approver-a'",
    )
    .bind(fixture.company_id)
    .execute(&pool)
    .await
    .expect("revoke approver after admission");
    assert_eq!(revoked.rows_affected(), 1);

    let result = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-approval-revoked-admission"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(bound_approval_body(
            &envelope,
            "approved",
            "revoked-approval-attempt",
        )),
    )
    .await
    .expect_err("approval decision revalidates the token inside its transaction");
    assert_eq!(result.0, StatusCode::UNAUTHORIZED);

    let (status, decision_event_count, receipt_count): (String, i64, i64) = sqlx::query_as(
        r#"SELECT approval.status,
                  (SELECT count(*) FROM run_execution_events event
                   WHERE event.run_id=$2 AND event.event_type='workflow_approval_decided'),
                  (SELECT count(*) FROM governance_events receipt WHERE receipt.company_id=$1
                   AND receipt.action='workflow_approval_decided'
                   AND receipt.subject_id=$3)
           FROM company_approval_requests approval
           WHERE approval.company_id=$1 AND approval.id=$4"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_run_id)
    .bind(approval_id.to_string())
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("inspect revoked workflow approval");
    assert_eq!(status, "pending");
    assert_eq!((decision_event_count, receipt_count), (0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn failed_approval_success_receipt_rolls_back_decision_and_event(pool: PgPool) {
    let fixture = seed_service_fixture(&pool).await;
    let (approval_id, envelope) = advance_to_ship_approval(&pool, &fixture).await;
    let body = bound_approval_body(&envelope, "approved", "workflow-receipt-failure");
    install_workflow_receipt_failure(&pool).await;

    let failed = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-approval-receipt-failure"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(body.clone()),
    )
    .await
    .expect_err("approval receipt failure aborts decision and run event");
    assert_eq!(failed.0, StatusCode::INTERNAL_SERVER_ERROR);

    let (status, has_decision_receipt, decision_event_count, governance_receipt_count): (
        String,
        bool,
        i64,
        i64,
    ) = sqlx::query_as(
        r#"SELECT approval.status,
                  approval.request_payload ? 'decision_receipt',
                  (SELECT count(*) FROM run_execution_events event
                   WHERE event.run_id=$2 AND event.event_type='workflow_approval_decided'),
                  (SELECT count(*) FROM governance_events receipt WHERE receipt.company_id=$1
                   AND receipt.action='workflow_approval_decided'
                   AND receipt.subject_id=$3)
           FROM company_approval_requests approval
           WHERE approval.company_id=$1 AND approval.id=$4"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_run_id)
    .bind(approval_id.to_string())
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .expect("inspect rolled-back approval decision");
    assert_eq!(status, "pending");
    assert!(!has_decision_receipt);
    assert_eq!((decision_event_count, governance_receipt_count), (0, 0));

    remove_workflow_receipt_failure(&pool).await;
    let approved = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-approval-receipt-retry"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(body),
    )
    .await
    .expect("retry after the receipt fault is removed");
    assert_eq!(approved.0["status"], "approved");
    let governance_receipt_count: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM governance_events WHERE company_id=$1
           AND action='workflow_approval_decided' AND subject_id=$2"#,
    )
    .bind(fixture.company_id)
    .bind(approval_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("successful retry governance receipt");
    assert_eq!(governance_receipt_count, 1);
}

fn principal_token_headers(raw: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        raw.parse().unwrap(),
    );
    headers
}

/// A verified human member's principal token; returns its principal text
/// (`human-membership:<uuid>`).
async fn seed_human_membership_token(
    pool: &PgPool,
    company_id: Uuid,
    approver_agent_id: Uuid,
    raw_token: &str,
) -> String {
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Workflow decider') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("seed human identity");
    let membership_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id) VALUES($1,$2,'member','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(human_id)
    .bind(approver_agent_id)
    .fetch_one(pool)
    .await
    .expect("seed human membership");
    let device_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,'Desktop','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$2) RETURNING id",
    )
    .bind(human_id)
    .bind(super::super::work_package_governance::hash_principal_token(
        &format!("device-{raw_token}"),
    ))
    .fetch_one(pool)
    .await
    .expect("seed human device");
    let authorization_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id",
    )
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(approver_agent_id)
    .fetch_one(pool)
    .await
    .expect("authorize human device");
    let principal: String = sqlx::query_scalar(
        "SELECT principal FROM company_human_principal_token_issue($1,$2,$3,60)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(super::super::work_package_governance::hash_principal_token(
        raw_token,
    ))
    .fetch_one(pool)
    .await
    .expect("issue human membership token");
    assert_eq!(principal, format!("human-membership:{membership_id}"));
    principal
}

/// Only people decide a workflow approval: a token bound to a runtime agent
/// binding is refused (403, receipted) even as the task's named DRI, and a
/// human membership principal named as DRI decides it.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn only_human_principals_decide_a_workflow_approval(pool: PgPool) {
    let fixture = seed_service_fixture(&pool).await;
    let (approval_id, envelope) = advance_to_ship_approval(&pool, &fixture).await;
    // Delegation admission is not what this test exercises: the company opts
    // out so a binding token and a human member reach the decision gates.
    sqlx::query(
        r#"UPDATE companies
           SET metadata = jsonb_set(
                 COALESCE(metadata, '{}'::jsonb), '{work_package_policy}',
                 COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                   || '{"enforce_delegation":"false"}'::jsonb)
           WHERE id=$1"#,
    )
    .bind(fixture.company_id)
    .execute(&pool)
    .await
    .unwrap();
    let workflow_task_id: Uuid = sqlx::query_scalar(
        "SELECT workflow_task_id FROM company_workflow_frames WHERE company_id=$1 AND approval_request_id=$2",
    )
    .bind(fixture.company_id)
    .bind(approval_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let name_dri = |dri: String| {
        let pool = pool.clone();
        async move {
            sqlx::query("UPDATE tasks SET owner_persona=$3 WHERE company_id=$1 AND id=$2")
                .bind(fixture.company_id)
                .bind(workflow_task_id)
                .bind(dri)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-workflow-human-deciders"),
        Some(pool.clone()),
    );

    let binding_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_bindings(company_id,label,runtime_kind) VALUES($1,'workflow-runtime','test') RETURNING id",
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let binding_raw = format!("hsmp_workflow_binding_{}", fixture.company_id);
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'workflow-runtime',$2,'test','agent_binding',$3)",
    )
    .bind(fixture.company_id)
    .bind(super::super::work_package_governance::hash_principal_token(
        &binding_raw,
    ))
    .bind(binding_id)
    .execute(&pool)
    .await
    .unwrap();
    name_dri("workflow-runtime".to_owned()).await;
    let refused = decide_approval(
        State(state.clone()),
        Path((fixture.company_id, approval_id)),
        principal_token_headers(&binding_raw),
        Extension(super::super::http_api::VerifiedMutationAdmission {
            company_id: fixture.company_id,
            actor: "workflow-runtime".to_owned(),
            platform_authority: false,
        }),
        Json(bound_approval_body(
            &envelope,
            "approved",
            "binding-decider",
        )),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1 .0["code"], "approval_human_membership_required");
    let receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND event_type='dispatch_refused' AND payload->>'approval_request_id'=$2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(fixture.company_id)
    .bind(approval_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("binding decider refusal receipt");
    assert_eq!(receipt["reason"], "approval_human_membership_required");
    let status: String =
        sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
            .bind(approval_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "pending", "a refused binding decides nothing");

    let approver_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,'workflow-membership-approver','owner','active')
           ON CONFLICT(company_id,name) DO UPDATE SET status='active'
           RETURNING id"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let human_raw = format!("hsmp_workflow_human_{}", fixture.company_id);
    let human =
        seed_human_membership_token(&pool, fixture.company_id, approver_id, &human_raw).await;
    name_dri(human.clone()).await;
    let approved = decide_approval(
        State(state),
        Path((fixture.company_id, approval_id)),
        principal_token_headers(&human_raw),
        Extension(super::super::http_api::VerifiedMutationAdmission {
            company_id: fixture.company_id,
            actor: human,
            platform_authority: false,
        }),
        Json(bound_approval_body(&envelope, "approved", "human-decider")),
    )
    .await
    .expect("a human member named as DRI decides");
    assert_eq!(approved.0["status"], "approved");
}

/// AG-3 through the handler: a model-backed admin that is not the DRI cannot
/// decide a DRI approval on owner/admin standing. A distinct human can decide.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn model_backed_admin_cannot_decide_dri_approval_as_owner_admin(pool: PgPool) {
    let fixture = seed_service_fixture(&pool).await;
    let (approval_id, envelope) = advance_to_ship_approval(&pool, &fixture).await;
    let (model_headers, model_admission, _) =
        seed_task_scope_admission(&pool, fixture.company_id, "model-admin", "admin").await;
    sqlx::query(
        "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
    )
    .bind(fixture.company_id)
    .execute(&pool)
    .await
    .unwrap();

    let refused = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-ag3-model-admin"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        model_headers.clone(),
        Extension(model_admission.clone()),
        Json(bound_approval_body(
            &envelope,
            "approved",
            "ag3-model-admin",
        )),
    )
    .await
    .unwrap_err();
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
    assert_eq!(refused.1 .0["code"], "approval_human_membership_required");
    let receipt: Value = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND event_type='dispatch_refused' AND payload->>'approval_request_id'=$2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(fixture.company_id)
    .bind(approval_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("workflow approval refusal receipt");
    assert_eq!(receipt["reason"], "approval_human_membership_required");
    let status: String =
        sqlx::query_scalar("SELECT status FROM company_approval_requests WHERE id=$1")
            .bind(approval_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        status, "pending",
        "a refused decision must not settle the approval"
    );

    // A distinct device-authorized human decides the approval.
    let approved = decide_approval(
        State(ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-workflow-ag3-human-admin"),
            Some(pool.clone()),
        )),
        Path((fixture.company_id, approval_id)),
        fixture.approver_headers.clone(),
        Extension(fixture.approver_admission.clone()),
        Json(bound_approval_body(
            &envelope,
            "approved",
            "ag3-human-admin",
        )),
    )
    .await
    .unwrap();
    assert_eq!(approved.0["status"], "approved");
}
