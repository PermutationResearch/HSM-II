use super::*;
use company_os_core::workflow_definition::compile_workflow_markdown;
use sqlx::PgPool;

struct SeededWorkflow {
    root_task_id: Uuid,
    root_run_id: Uuid,
    version_id: Uuid,
    plan: Vec<PlannedWorkflowNode>,
}

async fn seed_workflow_root(
    pool: &PgPool,
    company_id: Uuid,
    slug: &str,
    source: &str,
) -> SeededWorkflow {
    let compiled = compile_workflow_markdown(source).expect("compile seeded workflow");
    let definition_json = serde_json::to_value(compiled.definition()).unwrap();
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,$2,'test') RETURNING id",
    )
    .bind(company_id)
    .bind(slug)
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
    .bind(source)
    .bind(format!("sha256:{}", "c".repeat(64)))
    .bind(compiled.content_hash())
    .bind(SqlxJson(definition_json))
    .fetch_one(pool)
    .await
    .unwrap();
    let display_number: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(display_number),0)+1 FROM tasks WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let root_task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,display_number,capability_refs)
           VALUES($1,'Workflow root','in_progress',$2,$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(display_number)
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
    SeededWorkflow {
        root_task_id,
        root_run_id,
        version_id,
        plan: plan_sequential_workflow(compiled.definition()).unwrap(),
    }
}

#[test]
fn authored_waits_lower_only_to_existing_bounded_predicates() {
    let root = Uuid::new_v4();
    let (kind, args) = parse_authored_wait("workspace_artifact:proof/result.json", root).unwrap();
    assert_eq!(kind, WaitPredicateKind::WorkspaceArtifact);
    assert_eq!(args["path"], "proof/result.json");

    let task = Uuid::new_v4();
    let (kind, args) =
        parse_authored_wait(&format!("task_reaches_state:{task}:done,closed"), root).unwrap();
    assert_eq!(kind, WaitPredicateKind::TaskReachesState);
    assert_eq!(args["task_id"], task.to_string());
    assert_eq!(args["states"], json!(["done", "closed"]));

    assert!(parse_authored_wait("signal.deploy", root).is_err());
}

#[test]
fn wait_deadlines_are_bounded_and_never_implicit_infinite_waits() {
    assert!(wait_deadline(Some(1)).is_ok());
    assert!(wait_deadline(Some(7 * 24 * 60 * 60)).is_ok());
    assert!(wait_deadline(Some(0)).is_err());
    assert!(wait_deadline(Some(7 * 24 * 60 * 60 + 1)).is_err());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn canonical_child_task_releases_capacity_and_reconciles_once(pool: PgPool) {
    let source = r#"---
name: Sequential runtime proof
version: 1
---

```hsm-workflow
<Sequence id="delivery">
  <Task id="implement" profile="auto" capabilities="tests" />
  <Review id="review" profile="reviewer" independent="true" capabilities="review" />
  <Approval id="ship" authority="dri" />
</Sequence>
```
"#;
    let compiled = compile_workflow_markdown(source).expect("compile proof workflow");
    let definition_json = serde_json::to_value(compiled.definition()).unwrap();
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('workflow-lowering-proof','Workflow lowering proof') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let reviewer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'reviewer-a','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let producer_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'producer-a','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,'runtime-proof','test') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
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
    .bind(source)
    .bind(format!("sha256:{}", "b".repeat(64)))
    .bind(compiled.content_hash())
    .bind(SqlxJson(definition_json))
    .fetch_one(&pool)
    .await
    .unwrap();
    let root_task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,display_number,capability_refs)
           VALUES($1,'Root','in_progress',1,$2) RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!([{
        "kind": "workflow_definition",
        "workflow_definition_version_id": version_id,
        "content_hash": compiled.content_hash(),
    }])))
    .fetch_one(&pool)
    .await
    .unwrap();
    let root_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(root_task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let plan = plan_sequential_workflow(compiled.definition()).unwrap();
    let node = plan
        .iter()
        .find(|node| node.node_id == "implement")
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_admit($1,$2,$3,'implement','task',1,NULL,NULL,'admitter',NULL)",
    )
    .bind(company_id)
    .bind(root_run_id)
    .bind(version_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let frame_id = Uuid::parse_str(admitted.0["frame"]["id"].as_str().unwrap()).unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, root_run_id, frame_id)
        .await
        .unwrap();
    let progress = lower_queued_frame(
        &mut tx,
        company_id,
        root_run_id,
        root_task_id,
        &frame,
        node,
        "admitter",
        Some(60),
    )
    .await
    .unwrap();
    let child_task_id = Uuid::parse_str(progress["node_task_id"].as_str().unwrap()).unwrap();
    let condition_id = Uuid::parse_str(progress["wait_condition_id"].as_str().unwrap()).unwrap();
    tx.commit().await.unwrap();

    let root_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(root_run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(root_status, "deferred");
    let tagged_sensor: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND phase='sensor_parked' AND workflow_frame_id=$2",
    )
    .bind(root_run_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tagged_sensor, 1);

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let child_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,company_agent_id,status,external_system,finished_at
           ) VALUES($1,$2,$3,'success','hsm',clock_timestamp()) RETURNING id"#,
    )
    .bind(company_id)
    .bind(child_task_id)
    .bind(producer_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO spend_events(
               company_id,task_id,run_id,company_agent_id,agent_ref,kind,amount,unit
           ) VALUES($1,$2,$3,$4,'producer-a','llm_output_tokens',1.2500,'usd')"#,
    )
    .bind(company_id)
    .bind(child_task_id)
    .bind(child_run_id)
    .bind(producer_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(child_task_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let due = crate::company_os::wait_poller::due_conditions_tx(
        &mut tx,
        chrono::Utc::now() + chrono::Duration::seconds(1),
        10,
    )
    .await
    .unwrap()
    .into_iter()
    .find(|due| due.id == condition_id)
    .expect("workflow wait is due");
    crate::company_os::wait_poller::apply_verdict_tx(
        &mut tx,
        &due,
        &company_os_core::wait_condition::PredicateVerdict::Satisfied,
        chrono::Utc::now(),
    )
    .await
    .unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, root_run_id, frame_id)
        .await
        .unwrap();
    let reconciled = reconcile_active_frame(&mut tx, company_id, root_run_id, &frame, node)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(reconciled["state"], "succeeded");
    assert_eq!(reconciled["node_run_id"], child_run_id.to_string());
    assert_eq!(reconciled["spend_by_unit"]["usd"], "1.2500");
    let stored: (String, Option<String>, SqlxJson<Value>) = sqlx::query_as(
        "SELECT status,producer_actor,executor_evidence FROM company_workflow_frames WHERE id=$1",
    )
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.0, "succeeded");
    assert_eq!(stored.1.as_deref(), Some("producer-a"));
    assert_eq!(
        stored.2 .0["canonical_node_run_id"],
        child_run_id.to_string()
    );
    assert_eq!(stored.2 .0["spend_by_unit"]["usd"], "1.2500");
    let selector = &stored.2 .0["workflow_node_selector"];
    assert_eq!(
        selector["schema"],
        "hsm.company_os.workflow_node_selector.v1"
    );
    assert_eq!(selector["nodeId"], "implement");
    assert_eq!(selector["selectedAdapterClass"], "native");
    assert_eq!(selector["selectedProfile"], "auto");
    assert!(selector["rationale"]
        .as_str()
        .is_some_and(|value| !value.is_empty()));

    let review_node = plan.iter().find(|node| node.node_id == "review").unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_admit($1,$2,$3,'review','review',2,NULL,NULL,'producer-a','reviewer-a')",
    )
    .bind(company_id)
    .bind(root_run_id)
    .bind(version_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let review_frame_id = Uuid::parse_str(admitted.0["frame"]["id"].as_str().unwrap()).unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, root_run_id, review_frame_id)
        .await
        .unwrap();
    let progress = lower_queued_frame(
        &mut tx,
        company_id,
        root_run_id,
        root_task_id,
        &frame,
        review_node,
        "orchestrator",
        Some(60),
    )
    .await
    .unwrap();
    let review_task_id = Uuid::parse_str(progress["node_task_id"].as_str().unwrap()).unwrap();
    let review_condition_id =
        Uuid::parse_str(progress["wait_condition_id"].as_str().unwrap()).unwrap();
    tx.commit().await.unwrap();
    let assigned_reviewer: Option<String> =
        sqlx::query_scalar("SELECT owner_persona FROM tasks WHERE id=$1")
            .bind(review_task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(assigned_reviewer.as_deref(), Some("reviewer-a"));

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let review_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,company_agent_id,status,external_system,finished_at
           ) VALUES($1,$2,$3,'success','hsm',clock_timestamp()) RETURNING id"#,
    )
    .bind(company_id)
    .bind(review_task_id)
    .bind(reviewer_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(review_task_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let due = crate::company_os::wait_poller::due_conditions_tx(
        &mut tx,
        chrono::Utc::now() + chrono::Duration::seconds(1),
        10,
    )
    .await
    .unwrap()
    .into_iter()
    .find(|due| due.id == review_condition_id)
    .unwrap();
    crate::company_os::wait_poller::apply_verdict_tx(
        &mut tx,
        &due,
        &company_os_core::wait_condition::PredicateVerdict::Satisfied,
        chrono::Utc::now(),
    )
    .await
    .unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, root_run_id, review_frame_id)
        .await
        .unwrap();
    reconcile_active_frame(&mut tx, company_id, root_run_id, &frame, review_node)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let review_identity: (String, Option<String>) =
        sqlx::query_as("SELECT status,reviewer_actor FROM company_workflow_frames WHERE id=$1")
            .bind(review_frame_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(review_identity.0, "succeeded");
    assert_eq!(review_identity.1.as_deref(), Some("reviewer-a"));
    assert_ne!(child_run_id, review_run_id);

    let approval_node = plan.iter().find(|node| node.node_id == "ship").unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_admit($1,$2,$3,'ship','approval',3,NULL,NULL,'orchestrator',NULL)",
    )
    .bind(company_id)
    .bind(root_run_id)
    .bind(version_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let approval_frame_id = Uuid::parse_str(admitted.0["frame"]["id"].as_str().unwrap()).unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, root_run_id, approval_frame_id)
        .await
        .unwrap();
    let progress = lower_queued_frame(
        &mut tx,
        company_id,
        root_run_id,
        root_task_id,
        &frame,
        approval_node,
        "orchestrator",
        Some(60),
    )
    .await
    .unwrap();
    let approval_id = Uuid::parse_str(progress["approval_request_id"].as_str().unwrap()).unwrap();
    let approval_condition_id =
        Uuid::parse_str(progress["wait_condition_id"].as_str().unwrap()).unwrap();
    tx.commit().await.unwrap();
    sqlx::query(
        "UPDATE company_approval_requests SET status='approved',decided_by='approver-b',decided_at=clock_timestamp() WHERE id=$1",
    )
    .bind(approval_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let due = crate::company_os::wait_poller::due_conditions_tx(
        &mut tx,
        chrono::Utc::now() + chrono::Duration::seconds(1),
        10,
    )
    .await
    .unwrap()
    .into_iter()
    .find(|due| due.id == approval_condition_id)
    .unwrap();
    let verdict = crate::company_os::wait_poller::evaluate_condition_tx(&mut tx, &due)
        .await
        .unwrap();
    assert_eq!(
        verdict,
        company_os_core::wait_condition::PredicateVerdict::Satisfied
    );
    crate::company_os::wait_poller::apply_verdict_tx(&mut tx, &due, &verdict, chrono::Utc::now())
        .await
        .unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, root_run_id, approval_frame_id)
        .await
        .unwrap();
    reconcile_active_frame(&mut tx, company_id, root_run_id, &frame, approval_node)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let statuses = BTreeMap::from([
        ("implement".to_string(), WorkflowFrameStatus::Succeeded),
        ("review".to_string(), WorkflowFrameStatus::Succeeded),
        ("ship".to_string(), WorkflowFrameStatus::Succeeded),
    ]);
    assert_eq!(
        next_sequential_decision(&plan, &statuses),
        SequentialDecision::Complete
    );
    let frame_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_workflow_frames WHERE workflow_run_id=$1")
            .bind(root_run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        frame_count, 3,
        "each settled node must have exactly one attempt"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn authored_wait_resumes_and_settles_from_the_canonical_predicate(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('workflow-wait-proof','Workflow wait proof') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let gate_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'External gate','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let source = format!(
        r#"---
name: Wait runtime proof
version: 1
---

```hsm-workflow
<Sequence id="delivery">
  <Wait id="external-ready" predicate="task_reaches_state:{gate_task_id}:done" />
</Sequence>
```
"#
    );
    let seeded = seed_workflow_root(&pool, company_id, "wait-runtime-proof", &source).await;
    let node = seeded
        .plan
        .iter()
        .find(|node| node.node_id == "external-ready")
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_admit($1,$2,$3,$4,'wait',$5,NULL,NULL,'operator',NULL)",
    )
    .bind(company_id)
    .bind(seeded.root_run_id)
    .bind(seeded.version_id)
    .bind(&node.node_id)
    .bind(i32::try_from(node.node_order).unwrap())
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let frame_id = Uuid::parse_str(admitted.0["frame"]["id"].as_str().unwrap()).unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, seeded.root_run_id, frame_id)
        .await
        .unwrap();
    let progress = lower_queued_frame(
        &mut tx,
        company_id,
        seeded.root_run_id,
        seeded.root_task_id,
        &frame,
        node,
        "operator",
        Some(60),
    )
    .await
    .unwrap();
    let condition_id = Uuid::parse_str(progress["wait_condition_id"].as_str().unwrap()).unwrap();
    tx.commit().await.unwrap();

    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(gate_task_id)
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let due = crate::company_os::wait_poller::due_conditions_tx(
        &mut tx,
        chrono::Utc::now() + chrono::Duration::seconds(1),
        10,
    )
    .await
    .unwrap()
    .into_iter()
    .find(|due| due.id == condition_id)
    .unwrap();
    let verdict = crate::company_os::wait_poller::evaluate_condition_tx(&mut tx, &due)
        .await
        .unwrap();
    assert_eq!(
        verdict,
        company_os_core::wait_condition::PredicateVerdict::Satisfied
    );
    crate::company_os::wait_poller::apply_verdict_tx(&mut tx, &due, &verdict, chrono::Utc::now())
        .await
        .unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, seeded.root_run_id, frame_id)
        .await
        .unwrap();
    let reconciled = reconcile_active_frame(&mut tx, company_id, seeded.root_run_id, &frame, node)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(reconciled["state"], "succeeded");
    let evidence_events: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM run_execution_events
           WHERE run_id=$1 AND workflow_frame_id=$2
             AND phase IN ('sensor_parked','sensor_resumed')"#,
    )
    .bind(seeded.root_run_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(evidence_events, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn expired_authored_wait_fails_its_frame_before_the_root_run(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('workflow-wait-expiry','Workflow wait expiry') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let source = r#"---
name: Wait expiry proof
version: 1
---

```hsm-workflow
<Sequence id="delivery">
  <Wait id="never-arrives" predicate="workspace_artifact:proof/never.json" />
</Sequence>
```
"#;
    let seeded = seed_workflow_root(&pool, company_id, "wait-expiry-proof", source).await;
    let node = seeded
        .plan
        .iter()
        .find(|node| node.node_id == "never-arrives")
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_admit($1,$2,$3,$4,'wait',$5,NULL,NULL,'operator',NULL)",
    )
    .bind(company_id)
    .bind(seeded.root_run_id)
    .bind(seeded.version_id)
    .bind(&node.node_id)
    .bind(i32::try_from(node.node_order).unwrap())
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let frame_id = Uuid::parse_str(admitted.0["frame"]["id"].as_str().unwrap()).unwrap();
    let frame = frame_checkpoint(&mut tx, company_id, seeded.root_run_id, frame_id)
        .await
        .unwrap();
    let progress = lower_queued_frame(
        &mut tx,
        company_id,
        seeded.root_run_id,
        seeded.root_task_id,
        &frame,
        node,
        "operator",
        Some(1),
    )
    .await
    .unwrap();
    let condition_id = Uuid::parse_str(progress["wait_condition_id"].as_str().unwrap()).unwrap();
    tx.commit().await.unwrap();

    let future = chrono::Utc::now() + chrono::Duration::seconds(2);
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let due = crate::company_os::wait_poller::due_conditions_tx(&mut tx, future, 10)
        .await
        .unwrap()
        .into_iter()
        .find(|due| due.id == condition_id)
        .unwrap();
    let decision = crate::company_os::wait_poller::apply_verdict_tx(
        &mut tx,
        &due,
        &company_os_core::wait_condition::PredicateVerdict::Pending,
        future,
    )
    .await
    .unwrap();
    assert!(matches!(
        decision,
        company_os_core::wait_condition::WaitDecision::ExpireDeadline { .. }
    ));
    tx.commit().await.unwrap();

    let frame_and_run: (String, String) = sqlx::query_as(
        r#"SELECT frame.status,run.status
           FROM company_workflow_frames frame
           JOIN agent_runs run ON run.company_id=frame.company_id AND run.id=frame.workflow_run_id
           WHERE frame.id=$1"#,
    )
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(frame_and_run, ("failed".into(), "error".into()));
    let condition_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM run_wait_conditions WHERE id=$1)")
            .bind(condition_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!condition_exists);
}
