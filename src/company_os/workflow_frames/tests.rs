use super::*;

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
    let (operator_headers, operator_admission, _) =
        seed_task_scope_admission(pool, company_id, "operator-a", "worker").await;
    let (approver_headers, approver_admission, _) =
        seed_task_scope_admission(pool, company_id, "approver-a", "owner").await;
    let producer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'producer-a','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let reviewer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'reviewer-a','worker','active') RETURNING id",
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
  <Review id="review" profile="reviewer-a" independent="true" capabilities="review" />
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
    super::super::wait_poller::apply_verdict_tx(&mut tx, &due, &verdict, chrono::Utc::now())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn sequential_service_survives_restarts_and_hands_terminality_back_to_the_worker_lane(
    pool: PgPool,
) {
    let fixture = seed_service_fixture(&pool).await;

    let implement = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(implement["node"]["nodeId"], "implement");
    assert_eq!(implement["progress"]["worker_capacity_released"], true);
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
    let denied_state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-workflow-service-restart-denied"),
        Some(pool.clone()),
    );
    let denied = decide_approval(
        State(denied_state),
        Path((fixture.company_id, approval_id)),
        fixture.operator_headers.clone(),
        Extension(fixture.operator_admission.clone()),
        Json(ApprovalDecisionBody {
            decision: "approved".into(),
            ..Default::default()
        }),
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
        Json(ApprovalDecisionBody {
            decision: "approved".into(),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(approved.0["status"], "approved");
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
