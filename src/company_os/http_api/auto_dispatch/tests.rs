use super::*;

#[path = "tests/mixed_dependency_deadlock.rs"]
mod mixed_dependency_deadlock;

async fn seed_scheduler_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number,updated_at)
           VALUES($1,'Scheduler task','open','operator',1,now()-interval '1 minute')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed task");
    (company_id, task_id)
}

#[sqlx::test(migrations = "./migrations")]
async fn external_claim_must_settle_before_auto_dispatch_mutates(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-external-claim-gate").await;
    let bead_id = "hsm-dispatch-external-claim-gate";
    sqlx::query(
        r#"INSERT INTO bead_task_correlations(
               company_id,bead_id,task_id,phase,provenance,created_by
           ) VALUES($1,$2,$3,'linked','test','test')"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("link task to bead");

    let unsettled = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("unsettled claim query");
    assert!(unsettled.is_none());
    let (state, runs, receipts): (String, i64, i64) = sqlx::query_as(
        r#"SELECT t.state,
                  (SELECT count(*) FROM agent_runs r WHERE r.task_id=t.id),
                  (SELECT count(*) FROM governance_events e
                   WHERE e.company_id=t.company_id
                     AND e.subject_id=t.id::text
                     AND e.action='task_auto_dispatched')
           FROM tasks t WHERE t.id=$1 AND t.company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("load refused claim effects");
    assert_eq!(state, "open");
    assert_eq!(runs, 0, "refusal must not create an agent run");
    assert_eq!(receipts, 0, "refusal must not create a dispatch receipt");

    let (operation, created) = crate::company_os::bead_outbox::prepare(
        &pool,
        crate::company_os::bead_outbox::PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: crate::company_os::bead_outbox::Operation::Claim,
            idempotency_key: "dispatch-settled-claim",
            actor: "test",
        },
    )
    .await
    .expect("prepare claim through the supported outbox lifecycle");
    assert!(created);
    crate::company_os::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation.id,
        "dispatch-settled-claim-execution",
        "test-executor",
        "v1",
    )
    .await
    .expect("begin claim execution");
    crate::company_os::bead_outbox::settle_execution(
        &pool,
        company_id,
        operation.id,
        crate::company_os::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .expect("settle claim through the supported outbox lifecycle");

    let admitted = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("settled claim query");
    assert!(admitted.is_some(), "settled claim must admit dispatch");
}

#[sqlx::test(migrations = "./migrations")]
async fn claim_returns_snapshot_written_before_it_acquired_the_task_lock(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-locked-snapshot").await;
    let mut writer = pool.begin().await.expect("begin concurrent writer");
    sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *writer)
        .await
        .expect("lock task before claim");
    sqlx::query(
        "UPDATE tasks SET title='Locked snapshot',owner_persona='locked-agent' WHERE id=$1 AND company_id=$2",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&mut *writer)
    .await
    .expect("stage authoritative assignment update");

    let claim_pool = pool.clone();
    let claim_handle =
        tokio::spawn(async move { claim_auto_dispatch(&claim_pool, task_id, company_id).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !claim_handle.is_finished(),
        "claim must wait for the authoritative task writer"
    );
    writer.commit().await.expect("commit authoritative update");

    let claim = claim_handle
        .await
        .expect("join claim")
        .expect("claim query")
        .expect("admitted claim");
    assert_eq!(claim.actor, "locked-agent");
    assert_eq!(claim.task.title, "Locked snapshot");
    assert_eq!(claim.task.owner_persona.as_deref(), Some("locked-agent"));
}

#[sqlx::test(migrations = "./migrations")]
async fn dispatch_serializes_with_a_concurrent_company_capacity_writer(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-capacity-serialization").await;
    let occupied_task: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number)
           VALUES($1,'Occupied','in_progress','operator',2) RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,1,100)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut capacity_writer = pool.begin().await.unwrap();
    sqlx::query("SELECT company_id FROM company_autonomy_policies WHERE company_id=$1 FOR UPDATE")
        .bind(company_id)
        .execute(&mut *capacity_writer)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm')",
    )
    .bind(company_id)
    .bind(occupied_task)
    .execute(&mut *capacity_writer)
    .await
    .unwrap();

    let dispatch_pool = pool.clone();
    let dispatch =
        tokio::spawn(async move { claim_auto_dispatch(&dispatch_pool, task_id, company_id).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !dispatch.is_finished(),
        "dispatch must wait for the company capacity mutex"
    );
    capacity_writer.commit().await.unwrap();

    let admitted = dispatch.await.unwrap().unwrap();
    assert!(
        admitted.is_none(),
        "dispatch must observe the committed occupied slot"
    );
}
