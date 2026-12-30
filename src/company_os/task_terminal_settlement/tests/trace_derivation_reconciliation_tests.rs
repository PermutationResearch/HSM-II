use super::*;
use crate::company_os::trace_derivation_reconciler::reconcile_published_trace_derivations;
use crate::company_os::trace_store::{RunStats, SkillSnapshotAtRun, TraceStep, TraceWriter};
use serde_json::json;

async fn write_pending_lane_trace(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> Uuid {
    let skill_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_skills(
               company_id, slug, name, description, body, skill_path, source
           ) VALUES ($1, 'settlement-derived-skill', 'Settlement derived skill',
                     'fixture skill', 'Use the captured settlement evidence.',
                     'tests/settlement-derived-skill/SKILL.md', 'test')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed trace snapshot skill");
    let mut writer = TraceWriter::new(
        pool.clone(),
        company_id,
        Some(run_id),
        Some(task_id),
        "settlement-derivation-test".into(),
        "derive only after exact settlement",
        json!({"source":"settlement-derivation-test"}),
        Some(SkillSnapshotAtRun {
            skill_id,
            slug: "settlement-derived-skill".into(),
            version: "test-v1".into(),
            content_sha256: "test-content-sha256".into(),
            body_hash: "snapshot-body-hash".into(),
            body_excerpt: "snapshot body excerpt".into(),
        }),
    );
    writer.record_step(TraceStep::tool_start(
        1,
        "grep",
        Some(json!({"path":"src/company_os/trace_store.rs"})),
    ));
    let trace_id = writer
        .finish(
            "settlement_pending",
            None,
            RunStats {
                total_turns: 1,
                total_tool_calls: 1,
                total_tokens: Some(10),
                latency_ms: Some(2),
            },
        )
        .await
        .expect("persist pending-lane trace");
    sqlx::query(
        r#"UPDATE agent_run_traces
           SET derivation_policy=$2
           WHERE id=$1"#,
    )
    .bind(trace_id)
    .bind(sqlx::types::Json(json!({
        "auto_propose_success": true,
        "reflex_failure": true,
        "context_map_from_trace": true,
        "context_map_max_chars": 8000,
    })))
    .execute(pool)
    .await
    .expect("freeze enabled test policy");
    trace_id
}

async fn seed_exact_rerun_waiter(
    pool: &PgPool,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO trace_skill_promotions(
               company_id,trace_id,proposed_skill_slug,proposed_by,status,
               re_run_task_id,re_run_expected_run_id,re_run_claimed_at
           )
           SELECT $1,$2,'manual-rerun-waiter','manual_test','proposed',$3,$4,
                  trace.created_at - interval '1 second'
           FROM agent_run_traces trace
           WHERE trace.company_id=$1 AND trace.id=$2
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .bind(task_id)
    .bind(run_id)
    .fetch_one(pool)
    .await
    .expect("seed exact rerun waiter")
}

async fn assert_exact_derivations(
    pool: &PgPool,
    company_id: Uuid,
    trace_id: Uuid,
    rerun_promotion_id: Uuid,
) {
    let job: (String, i32, serde_json::Value) = sqlx::query_as(
        r#"SELECT status,attempt_count,result
           FROM company_trace_derivation_jobs
           WHERE company_id=$1 AND trace_id=$2"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(pool)
    .await
    .expect("completed derivation job");
    assert_eq!(job.0, "completed");
    assert_eq!(job.1, 0);
    assert_eq!(job.2["trace_to_skill"], "created");
    assert_eq!(job.2["re_run_outcome"], "updated");
    assert_eq!(job.2["context_map"], "created");

    let skill: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM trace_skill_promotions
              WHERE company_id=$1 AND trace_id=$2
                AND proposed_by='trace2skill_auto'),
             (SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='trace_skill_proposed'
                AND payload->>'trace_id'=$2::text)"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(pool)
    .await
    .expect("skill derivation counts");
    assert_eq!(skill, (1, 1));

    let context: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM context_map_proposals
              WHERE company_id=$1 AND trace_id=$2 AND proposed_by='peek_trace'),
             (SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='context_map_proposed'
                AND payload->>'trace_id'=$2::text)"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(pool)
    .await
    .expect("context derivation counts");
    assert_eq!(context, (1, 1));

    let rerun: (Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT re_run_trace_id,re_run_outcome FROM trace_skill_promotions WHERE id=$1",
    )
    .bind(rerun_promotion_id)
    .fetch_one(pool)
    .await
    .expect("rerun projection");
    assert_eq!(rerun, (Some(trace_id), Some("success".into())));
}

// Generate all placements of the trace relative to a rolled-back settlement
// and its committed retry. Poll after every step, including before publication.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn plan_properties_only_committed_settlement_publishes_once(pool: PgPool) {
    #[derive(Clone, Copy, Debug)]
    enum Action {
        Trace,
        Rollback,
        Commit,
    }
    use Action::{Commit, Rollback, Trace};

    for reconciled in [false, true] {
        for (index, schedule) in [
            [Trace, Rollback, Commit],
            [Rollback, Trace, Commit],
            [Rollback, Commit, Trace],
        ]
        .into_iter()
        .enumerate()
        {
            let case = format!("settle-{reconciled}-{index}");
            let (company, task) = seed(&pool, &case).await;
            let run = successful_run(&pool, company, task).await;
            link_and_settle_close(
                &pool, company, task, &case, run, &case, reconciled, "system",
            )
            .await;
            let mut trace = None;
            for (step, action) in schedule.into_iter().enumerate() {
                if matches!(action, Trace) {
                    let id = write_pending_lane_trace(&pool, company, task, run).await;
                    let waiter = seed_exact_rerun_waiter(&pool, company, id, task, run).await;
                    trace = Some((id, waiter));
                } else {
                    let mut tx = pool.begin().await.unwrap();
                    settle_task_terminal_tx(
                        &mut tx,
                        company,
                        task,
                        TerminalTaskState::Done,
                        Some(run),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    if matches!(action, Rollback) {
                        tx.rollback().await.unwrap();
                    } else {
                        tx.commit().await.unwrap();
                    }
                }
                // Both the trace and the commit exist only after the third action.
                let completed = reconcile_published_trace_derivations(&pool, 1)
                    .await
                    .unwrap();
                assert_eq!(
                    completed,
                    u64::from(step == 2),
                    "{case}, {schedule:?}, step {step}"
                );
                if let Some((id, _)) = trace {
                    let outcome: String =
                        sqlx::query_scalar("SELECT outcome FROM agent_run_traces WHERE id=$1")
                            .bind(id)
                            .fetch_one(&pool)
                            .await
                            .unwrap();
                    assert_eq!(
                        outcome,
                        if step == 2 {
                            "success"
                        } else {
                            "settlement_pending"
                        },
                        "{case}, {schedule:?}, step {step}"
                    );
                }
            }
            let (id, waiter) = trace.unwrap();
            assert_eq!(
                reconcile_published_trace_derivations(&pool, 1)
                    .await
                    .unwrap(),
                0,
                "{case}"
            );
            assert_exact_derivations(&pool, company, id, waiter).await;
        }
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn trace_first_promotion_enqueues_transactionally_and_derives_once(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "trace-derivation-trace-first").await;
    let run_id = successful_run(&pool, company_id, task_id).await;
    link_and_settle_close(
        &pool,
        company_id,
        task_id,
        "hsm-trace-derivation-trace-first",
        run_id,
        "trace-first",
        false,
        "system",
    )
    .await;
    let trace_id = write_pending_lane_trace(&pool, company_id, task_id, run_id).await;
    let rerun_promotion_id =
        seed_exact_rerun_waiter(&pool, company_id, trace_id, task_id, run_id).await;
    let queued_before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_trace_derivation_jobs WHERE trace_id=$1")
            .bind(trace_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued_before, 0, "pending trace must not enqueue");

    let mut rollback = pool.begin().await.unwrap();
    settle_task_terminal_tx(
        &mut rollback,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .unwrap()
    .unwrap();
    let queued_in_tx: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_trace_derivation_jobs WHERE trace_id=$1")
            .bind(trace_id)
            .fetch_one(&mut *rollback)
            .await
            .unwrap();
    assert_eq!(queued_in_tx, 1);
    rollback.rollback().await.unwrap();
    let queued_after_rollback: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_trace_derivation_jobs WHERE trace_id=$1")
            .bind(trace_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued_after_rollback, 0);

    let mut settlement = pool.begin().await.unwrap();
    settle_task_terminal_tx(
        &mut settlement,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .unwrap()
    .unwrap();
    settlement.commit().await.unwrap();
    assert_eq!(
        reconcile_published_trace_derivations(&pool, 10)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        reconcile_published_trace_derivations(&pool, 10)
            .await
            .unwrap(),
        0
    );
    assert_exact_derivations(&pool, company_id, trace_id, rerun_promotion_id).await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_first_trace_flush_and_dual_reconcilers_derive_once(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "trace-derivation-settlement-first").await;
    let run_id = successful_run(&pool, company_id, task_id).await;
    link_and_settle_close(
        &pool,
        company_id,
        task_id,
        "hsm-trace-derivation-settlement-first",
        run_id,
        "settlement-first",
        false,
        "system",
    )
    .await;
    let mut settlement = pool.begin().await.unwrap();
    settle_task_terminal_tx(
        &mut settlement,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .unwrap()
    .unwrap();
    settlement.commit().await.unwrap();

    let trace_id = write_pending_lane_trace(&pool, company_id, task_id, run_id).await;
    let outcome: String = sqlx::query_scalar("SELECT outcome FROM agent_run_traces WHERE id=$1")
        .bind(trace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(outcome, "success");
    let rerun_promotion_id =
        seed_exact_rerun_waiter(&pool, company_id, trace_id, task_id, run_id).await;

    let (left, right) = tokio::join!(
        reconcile_published_trace_derivations(&pool, 1),
        reconcile_published_trace_derivations(&pool, 1),
    );
    assert_eq!(left.unwrap() + right.unwrap(), 1);
    assert_exact_derivations(&pool, company_id, trace_id, rerun_promotion_id).await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn failed_derivation_rolls_back_every_projection_then_retries(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "trace-derivation-retry").await;
    let run_id = successful_run(&pool, company_id, task_id).await;
    let trace_id = write_pending_lane_trace(&pool, company_id, task_id, run_id).await;
    let rerun_promotion_id =
        seed_exact_rerun_waiter(&pool, company_id, trace_id, task_id, run_id).await;

    sqlx::query(
        r#"CREATE FUNCTION test_force_context_derivation_failure()
           RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN
               RAISE EXCEPTION 'forced context derivation failure';
           END $$"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"CREATE TRIGGER test_force_context_derivation_failure
           BEFORE INSERT ON context_map_proposals
           FOR EACH ROW EXECUTE FUNCTION test_force_context_derivation_failure()"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE agent_run_traces SET outcome='success' WHERE id=$1")
        .bind(trace_id)
        .execute(&pool)
        .await
        .unwrap();

    let failure = reconcile_published_trace_derivations(&pool, 1).await;
    assert!(failure.is_err());
    let failed_job: (String, i32, bool, bool) = sqlx::query_as(
        r#"SELECT status,attempt_count,last_error IS NOT NULL,available_at > now()
           FROM company_trace_derivation_jobs
           WHERE company_id=$1 AND trace_id=$2"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_job, ("pending".into(), 1, true, true));

    let partial_counts: (i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM trace_skill_promotions
              WHERE company_id=$1 AND trace_id=$2 AND proposed_by='trace2skill_auto'),
             (SELECT count(*) FROM context_map_proposals
              WHERE company_id=$1 AND trace_id=$2 AND proposed_by='peek_trace'),
             (SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='trace_skill_proposed'
                AND payload->>'trace_id'=$2::text),
             (SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='context_map_proposed'
                AND payload->>'trace_id'=$2::text)"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(partial_counts, (0, 0, 0, 0));
    let rerun_after_failure: (Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT re_run_trace_id,re_run_outcome FROM trace_skill_promotions WHERE id=$1",
    )
    .bind(rerun_promotion_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rerun_after_failure, (None, None));

    sqlx::query("DROP TRIGGER test_force_context_derivation_failure ON context_map_proposals")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DROP FUNCTION test_force_context_derivation_failure()")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"UPDATE company_trace_derivation_jobs
           SET available_at=now()
           WHERE company_id=$1 AND trace_id=$2"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        reconcile_published_trace_derivations(&pool, 1)
            .await
            .unwrap(),
        1
    );
    let completed_job: (String, i32, Option<String>) = sqlx::query_as(
        r#"SELECT status,attempt_count,last_error
           FROM company_trace_derivation_jobs
           WHERE company_id=$1 AND trace_id=$2"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(completed_job, ("completed".into(), 1, None));
    let final_counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM trace_skill_promotions
              WHERE company_id=$1 AND trace_id=$2 AND proposed_by='trace2skill_auto'),
             (SELECT count(*) FROM context_map_proposals
              WHERE company_id=$1 AND trace_id=$2 AND proposed_by='peek_trace')"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(final_counts, (1, 1));
    let rerun_after_retry: (Option<Uuid>, Option<String>) = sqlx::query_as(
        "SELECT re_run_trace_id,re_run_outcome FROM trace_skill_promotions WHERE id=$1",
    )
    .bind(rerun_promotion_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rerun_after_retry, (Some(trace_id), Some("success".into())));
}
