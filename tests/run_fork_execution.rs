//! Focused SQLx contract for the durable run-fork -> canonical runtime handoff.

use hyper_stigmergy::company_os::run_fork::{bind_branch_run, fork_run, ForkBranchSpec};
use hyper_stigmergy::company_os::run_fork_execution::{
    claim_branch_execution_dispatch, fail_branch_execution_dispatch, prepare_branch_execution,
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("fork-execution-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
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
