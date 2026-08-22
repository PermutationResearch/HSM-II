//! Focused SQLx contract for the durable run-fork -> canonical runtime handoff.

use hyper_stigmergy::company_os::run_fork::{bind_branch_run, fork_run, ForkBranchSpec};
use hyper_stigmergy::company_os::run_fork_execution::{
    claim_branch_execution_dispatch, fail_branch_execution_dispatch, prepare_branch_execution,
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use std::sync::Arc;
use uuid::Uuid;

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("fork-execution-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

struct FinalizableFork {
    company_id: Uuid,
    fork_id: Uuid,
    parent_task_id: Uuid,
    parent_run_id: Uuid,
    branch_ids: Vec<Uuid>,
    branch_task_ids: Vec<Uuid>,
    branch_run_ids: Vec<Uuid>,
}

async fn seed_finalizable_fork(pool: &PgPool, slug: &str) -> FinalizableFork {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("finalizable company");
    let parent_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'finalizable parent',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("finalizable parent task");
    let parent_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status)
         VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task_id)
    .fetch_one(pool)
    .await
    .expect("finalizable parent run");
    let fork = fork_run(
        pool,
        company_id,
        parent_run_id,
        0,
        "operator",
        &[
            ForkBranchSpec {
                label: "finalizable-a".into(),
                workspace_slug: "finalizable-a".into(),
                budget_scope: "finalizable/a".into(),
            },
            ForkBranchSpec {
                label: "finalizable-b".into(),
                workspace_slug: "finalizable-b".into(),
                budget_scope: "finalizable/b".into(),
            },
        ],
    )
    .await
    .expect("finalizable fork");

    let mut branch_task_ids = Vec::with_capacity(fork.branch_ids.len());
    let mut branch_run_ids = Vec::with_capacity(fork.branch_ids.len());
    for (index, branch_id) in fork.branch_ids.iter().copied().enumerate() {
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number)
             VALUES($1,$2,$3) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("finalizable branch {index}"))
        .bind(index as i32 + 2)
        .fetch_one(pool)
        .await
        .expect("finalizable branch task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status)
             VALUES($1,$2,'hsm','settlement_pending') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("finalizable branch run");
        sqlx::query(
            "UPDATE company_os_run_fork_branches
                SET branch_run_id=$3
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(branch_id)
        .bind(run_id)
        .execute(pool)
        .await
        .expect("bind finalizable branch run");
        sqlx::query(
            "UPDATE tasks SET state='close_pending',terminal_run_id=$3
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .execute(pool)
        .await
        .expect("stage finalizable branch task");
        sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(pool)
            .await
            .expect("settle finalizable branch task");
        branch_task_ids.push(task_id);
        branch_run_ids.push(run_id);
    }
    FinalizableFork {
        company_id,
        fork_id: fork.fork_id,
        parent_task_id,
        parent_run_id,
        branch_ids: fork.branch_ids,
        branch_task_ids,
        branch_run_ids,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn run_fork_budget_finalization_is_immutable_and_rejects_late_spend(pool: PgPool) {
    let fixture = seed_finalizable_fork(&pool, &format!("finalize-{}", Uuid::new_v4())).await;
    let parent_identity: (Uuid, Uuid) = sqlx::query_as(
        "SELECT fork.parent_run_id, task.id
           FROM company_os_run_forks fork
           JOIN agent_runs_stored run ON run.company_id=fork.company_id AND run.id=fork.parent_run_id
           JOIN tasks task ON task.company_id=run.company_id AND task.id=run.task_id
          WHERE fork.company_id=$1 AND fork.id=$2",
    )
    .bind(fixture.company_id)
    .bind(fixture.fork_id)
    .fetch_one(&pool)
    .await
    .expect("parent fork identity");
    assert_eq!(
        parent_identity,
        (fixture.parent_run_id, fixture.parent_task_id)
    );

    for (index, ((branch_id, task_id), run_id)) in fixture
        .branch_ids
        .iter()
        .zip(fixture.branch_task_ids.iter())
        .zip(fixture.branch_run_ids.iter())
        .enumerate()
    {
        let budget_scope: String = sqlx::query_scalar(
            "SELECT budget_scope FROM company_os_run_fork_branches
              WHERE company_id=$1 AND id=$2",
        )
        .bind(fixture.company_id)
        .bind(branch_id)
        .fetch_one(&pool)
        .await
        .expect("branch budget scope");
        sqlx::query(
            "INSERT INTO spend_events(
                 company_id,task_id,run_id,run_fork_branch_id,budget_scope,
                 kind,amount,unit,meta)
             VALUES($1,$2,$3,$4,$5,'llm_output_tokens',$6::numeric,'usd','{}'::jsonb)",
        )
        .bind(fixture.company_id)
        .bind(task_id)
        .bind(run_id)
        .bind(branch_id)
        .bind(budget_scope)
        .bind(if index == 0 { "0.1100" } else { "0.2200" })
        .execute(&pool)
        .await
        .expect("branch spend before finalization");
    }

    let finalization_id: Uuid =
        sqlx::query_scalar("SELECT company_finalize_run_fork_budget($1,$2,'finalization-test')")
            .bind(fixture.company_id)
            .bind(fixture.fork_id)
            .fetch_one(&pool)
            .await
            .expect("budget finalization");
    let retry_id: Uuid =
        sqlx::query_scalar("SELECT company_finalize_run_fork_budget($1,$2,'finalization-retry')")
            .bind(fixture.company_id)
            .bind(fixture.fork_id)
            .fetch_one(&pool)
            .await
            .expect("idempotent budget finalization retry");
    assert_eq!(retry_id, finalization_id);

    let finalization: (i64, i64, String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT branch_count,spend_event_count,finalized_by,snapshot
           FROM company_os_run_fork_budget_finalizations
          WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(finalization_id)
    .fetch_one(&pool)
    .await
    .expect("immutable finalization row");
    assert_eq!(finalization.0, 2);
    assert_eq!(finalization.1, 2);
    assert_eq!(finalization.2, "finalization-test");
    assert_eq!(
        finalization.3 .0["branches"].as_array().map(Vec::len),
        Some(2)
    );
    let finalization_branch_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_os_run_fork_budget_finalization_branches
          WHERE company_id=$1 AND finalization_id=$2",
    )
    .bind(fixture.company_id)
    .bind(finalization_id)
    .fetch_one(&pool)
    .await
    .expect("branch finalization rows");
    assert_eq!(finalization_branch_count, 2);

    let late_scope: String = sqlx::query_scalar(
        "SELECT budget_scope FROM company_os_run_fork_branches
          WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(fixture.branch_ids[0])
    .fetch_one(&pool)
    .await
    .expect("late spend scope");
    let late_spend = sqlx::query(
        "INSERT INTO spend_events(
             company_id,task_id,run_id,run_fork_branch_id,budget_scope,
             kind,amount,unit,meta)
         VALUES($1,$2,$3,$4,$5,'late_output',0.3300,'usd','{}'::jsonb)",
    )
    .bind(fixture.company_id)
    .bind(fixture.branch_task_ids[0])
    .bind(fixture.branch_run_ids[0])
    .bind(fixture.branch_ids[0])
    .bind(late_scope)
    .execute(&pool)
    .await;
    assert!(late_spend
        .expect_err("late branch spend must be rejected")
        .to_string()
        .contains("after fork budget finalization"));

    let spend_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM spend_events
          WHERE company_id=$1 AND run_fork_branch_id=$2",
    )
    .bind(fixture.company_id)
    .bind(fixture.branch_ids[0])
    .fetch_one(&pool)
    .await
    .expect("finalized spend id");
    let spend_update = sqlx::query("UPDATE spend_events SET amount=9.9900 WHERE id=$1")
        .bind(spend_id)
        .execute(&pool)
        .await;
    assert!(spend_update
        .expect_err("branch spend update must be rejected")
        .to_string()
        .contains("fork branch spend events are immutable"));
    let spend_delete = sqlx::query("DELETE FROM spend_events WHERE id=$1")
        .bind(spend_id)
        .execute(&pool)
        .await;
    assert!(spend_delete
        .expect_err("branch spend delete must be rejected")
        .to_string()
        .contains("fork branch spend events are append-only"));

    let finalization_update = sqlx::query(
        "UPDATE company_os_run_fork_budget_finalizations
            SET finalized_by='forged' WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(finalization_id)
    .execute(&pool)
    .await;
    assert!(finalization_update
        .expect_err("finalization update must be rejected")
        .to_string()
        .contains("run-fork budget finalization is immutable"));
    let branch_snapshot_update = sqlx::query(
        "UPDATE company_os_run_fork_budget_finalization_branches
            SET spend_total_amount=99.0000
          WHERE company_id=$1 AND finalization_id=$2",
    )
    .bind(fixture.company_id)
    .bind(finalization_id)
    .execute(&pool)
    .await;
    assert!(branch_snapshot_update
        .expect_err("branch finalization update must be rejected")
        .to_string()
        .contains("run-fork budget finalization is immutable"));
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_run_fork_budget_finalization_returns_one_snapshot(pool: PgPool) {
    let fixture = seed_finalizable_fork(&pool, &format!("finalize-race-{}", Uuid::new_v4())).await;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let finalize = |pool: PgPool, barrier: Arc<tokio::sync::Barrier>| async move {
        let mut tx = pool.begin().await.expect("finalizer transaction");
        barrier.wait().await;
        let id: Uuid = sqlx::query_scalar(
            "SELECT company_finalize_run_fork_budget($1,$2,'concurrent-finalizer')",
        )
        .bind(fixture.company_id)
        .bind(fixture.fork_id)
        .fetch_one(&mut *tx)
        .await
        .expect("serialized finalizer");
        tx.commit().await.expect("finalizer commit");
        id
    };
    let (left, right) = tokio::join!(
        finalize(pool.clone(), barrier.clone()),
        finalize(pool.clone(), barrier),
    );
    assert_eq!(left, right);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_os_run_fork_budget_finalizations
          WHERE company_id=$1 AND fork_id=$2",
    )
    .bind(fixture.company_id)
    .bind(fixture.fork_id)
    .fetch_one(&pool)
    .await
    .expect("one finalization row");
    assert_eq!(count, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn legacy_run_fork_gate_insert_is_refused(pool: PgPool) {
    let fixture = seed_finalizable_fork(&pool, &format!("legacy-gate-{}", Uuid::new_v4())).await;
    let legacy_gate = sqlx::query(
        "INSERT INTO company_flywheel_choice_run_fork_gates(
             company_id,fork_id,winner_branch_id,selected_by,
             selected_by_principal_id,selected_by_token_id,
             branch_evidence_digest,spend_evidence_digest,receipt_id)
         VALUES($1,$2,$3,'legacy-selector',$4,$5,$6,$6,$7)",
    )
    .bind(fixture.company_id)
    .bind(fixture.fork_id)
    .bind(fixture.branch_ids[0])
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .bind("0".repeat(64))
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await;
    assert!(legacy_gate
        .expect_err("legacy Gate insertion must be refused")
        .to_string()
        .contains("legacy run-fork Gates cannot authorize new policy"));
}

#[sqlx::test(migrations = "./migrations")]
async fn fork_execution_handoff_is_idempotent_and_generation_fenced(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let parent_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(
             company_id,title,specification,workspace_attachment_paths,
             capability_refs,display_number
         ) VALUES($1,'parent task','parent specification',
                  '[\"parent-workspace\"]'::jsonb,
                  '[{\"kind\":\"workflow_definition\",\"ref\":\"wf-1\"}]'::jsonb,
                  1)
         RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("parent task");
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
         VALUES($1,$2,'hsm','running','{}'::jsonb) RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .expect("parent run");
    sqlx::query(
        "INSERT INTO run_execution_events(
             run_id,company_id,task_id,event_seq,event_type,payload
         ) VALUES($1,$2,$3,1,'workflow_started','{\"node\":\"root\"}'::jsonb)",
    )
    .bind(parent_run)
    .bind(company_id)
    .bind(parent_task)
    .execute(&pool)
    .await
    .expect("parent event");
    let fork = fork_run(
        &pool,
        company_id,
        parent_run,
        1,
        "operator",
        &[
            ForkBranchSpec {
                label: "one".into(),
                workspace_slug: "fork-one".into(),
                budget_scope: "fork/one".into(),
            },
            ForkBranchSpec {
                label: "two".into(),
                workspace_slug: "fork-two".into(),
                budget_scope: "fork/two".into(),
            },
        ],
    )
    .await
    .expect("fork");

    let prepared = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
        .await
        .expect("prepare branch execution");
    assert_eq!(prepared.intents.len(), 2);
    assert_eq!(prepared.parent_event_count, 1);
    assert!(prepared.parent_history_digest.starts_with("sha256:"));
    let copied_refs: SqlxJson<Value> =
        sqlx::query_scalar("SELECT capability_refs FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(prepared.intents[0].branch_task_id)
            .fetch_one(&pool)
            .await
            .expect("branch capability refs");
    assert_eq!(
        copied_refs.0,
        json!([{ "kind": "workflow_definition", "ref": "wf-1" }])
    );
    let lineage: (Option<Uuid>, Option<Uuid>, Option<i64>) = sqlx::query_as(
        "SELECT parent_task_id,forked_from_task_id,forked_from_seq
           FROM tasks WHERE id=$1",
    )
    .bind(prepared.intents[0].branch_task_id)
    .fetch_one(&pool)
    .await
    .expect("branch lineage");
    assert_eq!(lineage, (Some(parent_task), Some(parent_task), Some(1)));

    let retry = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
        .await
        .expect("idempotent preparation retry");
    assert_eq!(
        retry
            .intents
            .iter()
            .map(|intent| intent.branch_task_id)
            .collect::<Vec<_>>(),
        prepared
            .intents
            .iter()
            .map(|intent| intent.branch_task_id)
            .collect::<Vec<_>>()
    );

    let branch = &prepared.intents[0];
    let generation = Uuid::new_v4();
    let claim =
        claim_branch_execution_dispatch(&pool, company_id, branch.branch_id, generation, "runtime")
            .await
            .expect("claim dispatch");
    assert!(claim.claimed);
    let child_run = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO agent_runs(
             id,company_id,task_id,external_system,status,meta
         ) VALUES($1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4))",
    )
    .bind(child_run)
    .bind(company_id)
    .bind(branch.branch_task_id)
    .bind(generation.to_string())
    .execute(&pool)
    .await
    .expect("canonical child run");
    assert!(
        bind_branch_run(&pool, company_id, branch.branch_id, child_run, "runtime")
            .await
            .expect("bind canonical child run")
            .bound
    );
    let bound: (String, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT state,branch_run_id,dispatch_generation
           FROM company_os_run_fork_branch_execution_intents
          WHERE company_id=$1 AND branch_id=$2",
    )
    .bind(company_id)
    .bind(branch.branch_id)
    .fetch_one(&pool)
    .await
    .expect("bound intent");
    assert_eq!(bound, ("bound".into(), Some(child_run), Some(generation)));

    let second = &prepared.intents[1];
    let second_generation = Uuid::new_v4();
    claim_branch_execution_dispatch(
        &pool,
        company_id,
        second.branch_id,
        second_generation,
        "runtime",
    )
    .await
    .expect("claim second branch");
    let wrong_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
         VALUES($1,$2,'hsm','running',jsonb_build_object('dispatch_generation',$3))
         RETURNING id",
    )
    .bind(company_id)
    .bind(second.branch_task_id)
    .bind(Uuid::new_v4().to_string())
    .fetch_one(&pool)
    .await
    .expect("wrong-generation run");
    let error = bind_branch_run(&pool, company_id, second.branch_id, wrong_run, "runtime")
        .await
        .expect_err("wrong generation must be refused");
    assert!(error.contains("generation"), "{error}");
    assert!(fail_branch_execution_dispatch(
        &pool,
        company_id,
        second.branch_id,
        second_generation,
        "worker_generation_mismatch",
        "runtime",
    )
    .await
    .expect("record failure"));
    assert!(!fail_branch_execution_dispatch(
        &pool,
        company_id,
        second.branch_id,
        second_generation,
        "worker_generation_mismatch",
        "runtime",
    )
    .await
    .expect("failure retry"));
}

#[sqlx::test(migrations = "./migrations")]
async fn fork_rejects_future_and_gapped_parent_prefixes(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let parent_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'prefix parent',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("parent task");
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status)
         VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .expect("parent run");
    let branches = || {
        vec![
            ForkBranchSpec {
                label: "prefix-a".into(),
                workspace_slug: "prefix-a".into(),
                budget_scope: "prefix/a".into(),
            },
            ForkBranchSpec {
                label: "prefix-b".into(),
                workspace_slug: "prefix-b".into(),
                budget_scope: "prefix/b".into(),
            },
        ]
    };

    let future = fork_run(&pool, company_id, parent_run, 1, "operator", &branches())
        .await
        .expect_err("a future fork point must be refused");
    assert!(
        future.contains("exact contiguous parent event prefix"),
        "{future}"
    );

    sqlx::query(
        "INSERT INTO run_execution_events(
             run_id,company_id,task_id,event_seq,event_type,payload)
         VALUES($1,$2,$3,1,'started','{}'::jsonb),
               ($1,$2,$3,3,'finished','{}'::jsonb)",
    )
    .bind(parent_run)
    .bind(company_id)
    .bind(parent_task)
    .execute(&pool)
    .await
    .expect("gapped parent events");
    let gapped = fork_run(&pool, company_id, parent_run, 3, "operator", &branches())
        .await
        .expect_err("a gapped fork point must be refused");
    assert!(
        gapped.contains("exact contiguous parent event prefix"),
        "{gapped}"
    );

    let exact = fork_run(&pool, company_id, parent_run, 1, "operator", &branches())
        .await
        .expect("the exact terminal prefix is valid");
    let prepared = prepare_branch_execution(&pool, company_id, exact.fork_id, "operator")
        .await
        .expect("exact prefix can be prepared");
    assert_eq!(prepared.fork_point_sequence, 1);
    assert_eq!(prepared.parent_event_count, 1);
    assert!(prepared.parent_history_digest.starts_with("sha256:"));
}

#[sqlx::test(migrations = "./migrations")]
async fn mid_run_fork_freezes_only_the_parent_prefix(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let parent_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'mid-run parent',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("parent task");
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status)
         VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .expect("parent run");

    for sequence in 1..=3_i64 {
        sqlx::query(
            "INSERT INTO run_execution_events(
                 run_id,company_id,task_id,event_seq,event_type,payload
             ) VALUES($1,$2,$3,$4,'workflow_step',jsonb_build_object('sequence',$4))",
        )
        .bind(parent_run)
        .bind(company_id)
        .bind(parent_task)
        .bind(sequence)
        .execute(&pool)
        .await
        .expect("parent event");
    }

    let fork = fork_run(
        &pool,
        company_id,
        parent_run,
        2,
        "operator",
        &[
            ForkBranchSpec {
                label: "prefix-a".into(),
                workspace_slug: "fork-prefix-a".into(),
                budget_scope: "fork/prefix-a".into(),
            },
            ForkBranchSpec {
                label: "prefix-b".into(),
                workspace_slug: "fork-prefix-b".into(),
                budget_scope: "fork/prefix-b".into(),
            },
        ],
    )
    .await
    .expect("mid-run fork");

    let prepared = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
        .await
        .expect("prepare mid-run branches");
    assert_eq!(prepared.fork_point_sequence, 2);
    assert_eq!(prepared.parent_event_count, 2);
    assert!(prepared.parent_history_digest.starts_with("sha256:"));

    let lineage: (Option<Uuid>, Option<i64>) = sqlx::query_as(
        "SELECT forked_from_task_id,forked_from_seq
           FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(prepared.intents[0].branch_task_id)
    .fetch_one(&pool)
    .await
    .expect("branch lineage");
    assert_eq!(lineage, (Some(parent_task), Some(2)));

    // Events after the fork point are valid parent history, but they are not
    // part of the branch's immutable replay prefix. A later preparation retry
    // must therefore retain the original count and digest.
    sqlx::query(
        "INSERT INTO run_execution_events(
             run_id,company_id,task_id,event_seq,event_type,payload
         ) VALUES($1,$2,$3,4,'workflow_step',jsonb_build_object('sequence',4))",
    )
    .bind(parent_run)
    .bind(company_id)
    .bind(parent_task)
    .execute(&pool)
    .await
    .expect("post-fork parent event");

    let retry = prepare_branch_execution(&pool, company_id, fork.fork_id, "operator")
        .await
        .expect("idempotent mid-run preparation retry");
    assert_eq!(retry.parent_event_count, prepared.parent_event_count);
    assert_eq!(retry.parent_history_digest, prepared.parent_history_digest);
    assert_eq!(
        retry
            .intents
            .iter()
            .map(|intent| intent.branch_task_id)
            .collect::<Vec<_>>(),
        prepared
            .intents
            .iter()
            .map(|intent| intent.branch_task_id)
            .collect::<Vec<_>>()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn bound_branch_can_settle_without_changing_run_identity(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let parent_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'settlement parent',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("parent task");
    let parent_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status)
         VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(parent_task)
    .fetch_one(&pool)
    .await
    .expect("parent run");
    let fork = fork_run(
        &pool,
        company_id,
        parent_run,
        0,
        "operator",
        &[
            ForkBranchSpec {
                label: "settlement-a".into(),
                workspace_slug: "settlement-a".into(),
                budget_scope: "settlement/a".into(),
            },
            ForkBranchSpec {
                label: "settlement-b".into(),
                workspace_slug: "settlement-b".into(),
                budget_scope: "settlement/b".into(),
            },
        ],
    )
    .await
    .expect("fork");
    let branch_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'settlement branch',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("branch task");
    let branch_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status)
         VALUES($1,$2,'hsm','running') RETURNING id",
    )
    .bind(company_id)
    .bind(branch_task)
    .fetch_one(&pool)
    .await
    .expect("branch run");

    bind_branch_run(&pool, company_id, fork.branch_ids[0], branch_run, "runtime")
        .await
        .expect("bind branch run");
    sqlx::query(
        "UPDATE company_os_run_fork_branches
            SET state='won', settled_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(fork.branch_ids[0])
    .execute(&pool)
    .await
    .expect("settlement must preserve an already-bound run identity");

    let identity: (String, Option<Uuid>, bool) = sqlx::query_as(
        "SELECT state, branch_run_id, settled_at IS NOT NULL
           FROM company_os_run_fork_branches
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(fork.branch_ids[0])
    .fetch_one(&pool)
    .await
    .expect("settled branch");
    assert_eq!(identity, ("won".into(), Some(branch_run), true));

    let clear =
        sqlx::query("UPDATE company_os_run_fork_branches SET branch_run_id=NULL WHERE id=$1")
            .bind(fork.branch_ids[0])
            .execute(&pool)
            .await;
    assert!(
        clear.is_err(),
        "a bound branch run identity must not be cleared"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn terminal_receipt_replay_is_idempotent_but_conflicts_are_rejected(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number)
         VALUES($1,'terminal replay task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("terminal replay task");

    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("canonical terminal transition");

    let receipt: (
        Uuid,
        i64,
        i64,
        String,
        String,
        String,
        String,
        SqlxJson<Value>,
    ) = sqlx::query_as(
        "SELECT id,sequence,terminal_generation,terminal_state,receipt_kind,
                    previous_hash,receipt_hash,payload
               FROM company_terminal_receipts
              WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("canonical terminal receipt");
    let before_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_terminal_receipts WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("terminal receipt count");

    let replay_id = Uuid::new_v4();
    let replay_result = sqlx::query(
        "INSERT INTO company_terminal_receipts(
             id,company_id,sequence,task_id,run_id,terminal_generation,
             terminal_state,receipt_kind,previous_hash,receipt_hash,payload
         ) VALUES($1,$2,$3,$4,NULL,$5,$6,$7,$8,$9,$10)",
    )
    .bind(replay_id)
    .bind(company_id)
    .bind(receipt.1 + 1)
    .bind(task_id)
    .bind(receipt.2)
    .bind(&receipt.3)
    .bind(&receipt.4)
    .bind(&receipt.5)
    .bind(&receipt.6)
    .bind(&receipt.7)
    .execute(&pool)
    .await
    .expect("identical semantic terminal replay is idempotent");
    assert_eq!(replay_result.rows_affected(), 0);
    let after_identical_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_terminal_receipts WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("identical replay count");
    assert_eq!(after_identical_count, before_count);

    let conflicting = sqlx::query(
        "INSERT INTO company_terminal_receipts(
             id,company_id,sequence,task_id,run_id,terminal_generation,
             terminal_state,receipt_kind,previous_hash,receipt_hash,payload
         ) VALUES($1,$2,$3,$4,NULL,$5,$6,$7,$8,$9,$10)",
    )
    .bind(Uuid::new_v4())
    .bind(company_id)
    .bind(receipt.1 + 2)
    .bind(task_id)
    .bind(receipt.2)
    .bind(&receipt.3)
    .bind(&receipt.4)
    .bind(&receipt.5)
    .bind(&receipt.6)
    .bind(SqlxJson(json!({"conflict": true})))
    .execute(&pool)
    .await;
    assert!(conflicting
        .expect_err("conflicting semantic terminal replay must fail")
        .to_string()
        .contains("conflicting terminal receipt replay payload"));
}
