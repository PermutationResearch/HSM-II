use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn blocker_feedback_defers_learning_until_the_run_is_published(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('pending-blocker-feedback','pending blocker feedback') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'pending feedback task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed task");
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,external_system,status,summary,meta
           ) VALUES(
               $1,$2,'test','settlement_pending','connection timed out: withheld result',
               '{"private_result":"never derive while pending"}'
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed pending run");
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-pending-blocker-feedback"),
        Some(pool.clone()),
    );

    let _pending_feedback = post_run_feedback(
        State(state.clone()),
        Path((company_id, run_id)),
        Json(FeedbackBody {
            actor: "reviewer".into(),
            body: "investigate before settlement".into(),
            kind: Some("blocker".into()),
            step_index: None,
            step_external_id: None,
        }),
    )
    .await
    .expect("feedback itself remains available while pending");
    let pending_derivations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_failure_events WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count pending derivations");
    assert_eq!(pending_derivations, 0);

    sqlx::query("UPDATE agent_runs SET status='error',finished_at=now() WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("publish run for regression");
    let mut publication = company_os_core::database::begin_tenant_transaction(&pool, company_id)
        .await
        .expect("begin tenant-scoped publication");
    feedback_learning::derive_for_published_run_tx(&mut publication, company_id, run_id)
        .await
        .expect("derive the original persisted blocker");
    publication.commit().await.expect("commit derivation");
    let evidence: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT evidence FROM run_failure_events WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("load published derivation");
    assert_eq!(
        evidence.0["summary_excerpt"],
        "connection timed out: withheld result"
    );
    let feedback_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_feedback_events WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count original feedback");
    assert_eq!(
        feedback_count, 1,
        "derivation must not require a second post"
    );
}
