use super::*;

async fn seed_composition_fixture(
    pool: &PgPool,
    slug: &str,
    source: &str,
) -> WorkflowServiceFixture {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(format!("workflow-{slug}"))
            .bind(format!("Workflow {slug}"))
            .fetch_one(pool)
            .await
            .unwrap();
    let gate_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Unused gate','open',1) RETURNING id",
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
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'reviewer','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let compiled = compile_workflow_markdown(source).unwrap();
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,$2,'test') RETURNING id",
    )
    .bind(company_id)
    .bind(format!("{slug}-definition"))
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
    .bind(format!("sha256:{}", "e".repeat(64)))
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
           ) VALUES($1,$2,'in_progress',2,'approver-a',$3) RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!("{slug} root"))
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

async fn settle_child(
    pool: &PgPool,
    fixture: &WorkflowServiceFixture,
    task_id: Uuid,
    run_status: &str,
    spend: Option<&str>,
) -> Uuid {
    settle_child_as(
        pool,
        fixture,
        task_id,
        fixture.producer_id,
        run_status,
        spend,
    )
    .await
}

async fn settle_child_as(
    pool: &PgPool,
    fixture: &WorkflowServiceFixture,
    task_id: Uuid,
    agent_id: Uuid,
    run_status: &str,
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
           ) VALUES($1,$2,$3,$4,'hsm',clock_timestamp()) RETURNING id"#,
    )
    .bind(fixture.company_id)
    .bind(task_id)
    .bind(agent_id)
    .bind(run_status)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    if let Some(spend) = spend {
        sqlx::query(
            r#"INSERT INTO spend_events(company_id,task_id,run_id,company_agent_id,kind,amount,unit)
               VALUES($1,$2,$3,$4,'llm_output_tokens',$5::numeric,'usd')"#,
        )
        .bind(fixture.company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(agent_id)
        .bind(spend)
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reviewer_loop_stops_on_typed_approval_and_skips_repair(pool: PgPool) {
    let source = r#"---
name: Reviewer loop proof
version: 1
---

```hsm-workflow
<Loop id="review-loop" maxIterations="2" until="review.approved">
  <Task id="work" sandbox="workspace" />
  <Review id="review" profile="reviewer" independent="true" />
  <Task id="repair" when="!review.approved" sandbox="workspace" />
</Loop>
```
"#;
    let fixture = seed_composition_fixture(&pool, "review-loop", source).await;

    let work = admit_from_fresh_service(&pool, &fixture).await;
    let work_task = Uuid::parse_str(
        work["progress"]["admitted"]["node_task_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    settle_child(&pool, &fixture, work_task, "success", Some("0.1000")).await;

    let review = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(review["progress"]["admitted"]["node_id"], "review");
    let review_task = Uuid::parse_str(
        review["progress"]["admitted"]["node_task_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    settle_child_as(
        &pool,
        &fixture,
        review_task,
        fixture.reviewer_id,
        "success",
        Some("0.0500"),
    )
    .await;

    let skipped = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(skipped["progress"]["admitted"]["node_id"], "repair");
    assert_eq!(skipped["progress"]["skipped"], true);
    assert_eq!(skipped["progress"]["admitted"]["status"], "skipped");

    let stopped = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(stopped["progress"]["state"], "succeeded");
    assert_eq!(stopped["progress"]["stop_condition_satisfied"], true);
    assert_eq!(stopped["progress"]["iteration"], 1);
    assert_eq!(stopped["progress"]["spend_by_unit"]["usd"], "0.1500");
    let iteration_two: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_frames WHERE workflow_run_id=$1 AND iteration_index=2",
    )
    .bind(fixture.root_run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(iteration_two, 0);
}

fn task_ids(response: &Value) -> Vec<Uuid> {
    response["progress"]["admitted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| Uuid::parse_str(child["node_task_id"].as_str().unwrap()).unwrap())
        .collect()
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn parallel_is_restart_safe_capacity_bounded_isolated_and_exactly_joined(pool: PgPool) {
    let source = r#"---
name: Bounded parallel proof
version: 1
budgets:
  maxSpendMicros: 10000000
  maxParallelism: 2
---

```hsm-workflow
<Parallel id="fleet" maxConcurrency="3">
  <Task id="a" sandbox="isolated" />
  <Task id="b" sandbox="isolated" />
  <Task id="c" sandbox="isolated" />
</Parallel>
```
"#;
    let fixture = seed_composition_fixture(&pool, "parallel-proof", source).await;

    let first = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(first["node"]["nodeId"], "fleet");
    assert_eq!(first["progress"]["max_concurrency"], 2);
    assert_eq!(first["progress"]["active_children"], 2);
    let first_tasks = task_ids(&first);
    assert_eq!(first_tasks.len(), 2);
    assert_ne!(first_tasks[0], first_tasks[1]);
    let first_keys = first["progress"]["admitted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| child["isolation_key"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_ne!(first_keys[0], first_keys[1]);

    let restart = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(restart["decision"], "resume_existing");
    assert_eq!(restart["progress"]["decision"], "capacity_held");
    let child_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_frames WHERE workflow_run_id=$1 AND parent_frame_id IS NOT NULL",
    )
    .bind(fixture.root_run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(child_count, 2, "restart cannot duplicate active children");
    let wait_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM run_wait_conditions WHERE run_id=$1")
            .bind(fixture.root_run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(wait_count, 0, "parallel children do not create root waits");

    settle_child(&pool, &fixture, first_tasks[0], "success", Some("1.2500")).await;
    settle_child(&pool, &fixture, first_tasks[1], "success", Some("2.7500")).await;
    let replacement = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(
        replacement["progress"]["admitted"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(replacement["progress"]["active_children"], 1);
    let final_task = task_ids(&replacement)[0];
    settle_child(&pool, &fixture, final_task, "success", Some("0.5000")).await;

    let joined = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(joined["progress"]["state"], "succeeded");
    assert_eq!(joined["progress"]["join_rule"], "all_success");
    assert_eq!(joined["progress"]["spend_by_unit"]["usd"], "4.5000");
    let isolation_refs: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM tasks task
           WHERE task.company_id=$1 AND task.parent_task_id=$2
             AND EXISTS (
                 SELECT 1 FROM jsonb_array_elements(task.capability_refs) ref
                 WHERE ref->>'kind'='workflow_isolation'
                   AND length(ref->>'isolation_key') > 0
             )"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.root_task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(isolation_refs, 3);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn loop_uses_iteration_frames_and_returns_a_human_gate_on_exhaustion(pool: PgPool) {
    let source = r#"---
name: Loop exhaustion proof
version: 1
---

```hsm-workflow
<Loop id="debug" maxIterations="2" until="validation.passed">
  <Task id="validate" output="validation" sandbox="workspace" />
</Loop>
```
"#;
    let fixture = seed_composition_fixture(&pool, "loop-exhaustion", source).await;

    let first = admit_from_fresh_service(&pool, &fixture).await;
    let first_task = Uuid::parse_str(
        first["progress"]["admitted"]["node_task_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    settle_child(&pool, &fixture, first_task, "error", Some("0.1000")).await;
    let second = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(second["progress"]["next_iteration"], 2);
    let second_task = Uuid::parse_str(
        second["progress"]["admitted"]["node_task_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_ne!(first_task, second_task);
    settle_child(&pool, &fixture, second_task, "error", Some("0.2000")).await;
    let exhausted = admit_from_fresh_service(&pool, &fixture).await;
    assert_eq!(exhausted["progress"]["state"], "failed");
    assert_eq!(exhausted["progress"]["reason"], "max_iterations_exhausted");
    assert_eq!(
        exhausted["progress"]["next_legal_action"],
        "human_gate_required"
    );
    assert_eq!(exhausted["progress"]["spend_by_unit"]["usd"], "0.3000");
    let iterations: Vec<i32> = sqlx::query_scalar(
        r#"SELECT iteration_index FROM company_workflow_frames
           WHERE workflow_run_id=$1 AND parent_frame_id IS NOT NULL
           ORDER BY iteration_index"#,
    )
    .bind(fixture.root_run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(iterations, [1, 2]);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn cancellation_and_exact_budget_exhaustion_admit_no_new_children(pool: PgPool) {
    let cancellation_source = r#"---
name: Cancellation proof
version: 1
---

```hsm-workflow
<Parallel id="fleet" maxConcurrency="1">
  <Task id="a" sandbox="isolated" />
  <Task id="b" sandbox="isolated" />
</Parallel>
```
"#;
    let cancelled_fixture =
        seed_composition_fixture(&pool, "parallel-cancel", cancellation_source).await;
    let admitted = admit_from_fresh_service(&pool, &cancelled_fixture).await;
    let active_task = task_ids(&admitted)[0];
    let active_run: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,company_agent_id,status,external_system)
           VALUES($1,$2,$3,'running','hsm') RETURNING id"#,
    )
    .bind(cancelled_fixture.company_id)
    .bind(active_task)
    .bind(cancelled_fixture.producer_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE agent_runs SET status='cancelled' WHERE company_id=$1 AND id=$2")
        .bind(cancelled_fixture.company_id)
        .bind(cancelled_fixture.root_run_id)
        .execute(&pool)
        .await
        .unwrap();
    let cancelled = admit_from_fresh_service(&pool, &cancelled_fixture).await;
    assert_eq!(cancelled["progress"]["state"], "cancelled");
    assert_eq!(cancelled["progress"]["new_admission_refused"], true);
    let cancelled_children: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM company_workflow_frames WHERE workflow_run_id=$1 AND parent_frame_id IS NOT NULL",
    )
    .bind(cancelled_fixture.root_run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(cancelled_children, ["cancelled"]);
    let active_run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(active_run)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(active_run_status, "cancelled");

    let budget_source = r#"---
name: Budget proof
version: 1
budgets:
  maxSpendMicros: 100
---

```hsm-workflow
<Parallel id="fleet" maxConcurrency="1">
  <Task id="a" sandbox="isolated" />
  <Task id="b" sandbox="isolated" />
</Parallel>
```
"#;
    let budget_fixture = seed_composition_fixture(&pool, "parallel-budget", budget_source).await;
    let first = admit_from_fresh_service(&pool, &budget_fixture).await;
    let first_task = task_ids(&first)[0];
    sqlx::query(
        r#"INSERT INTO spend_events(company_id,task_id,kind,amount,unit)
           VALUES($1,$2,'llm_output_tokens',0.0001,'usd')"#,
    )
    .bind(budget_fixture.company_id)
    .bind(first_task)
    .execute(&pool)
    .await
    .unwrap();
    let exhausted = admit_from_fresh_service(&pool, &budget_fixture).await;
    assert_eq!(exhausted["progress"]["state"], "failed");
    assert_eq!(exhausted["progress"]["hard_stop"], "budget_exhausted");
    assert_eq!(exhausted["progress"]["new_admission_refused"], true);
    let budget_children: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_frames WHERE workflow_run_id=$1 AND parent_frame_id IS NOT NULL",
    )
    .bind(budget_fixture.root_run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(budget_children, 1, "budget hard stop cannot admit child b");
}
