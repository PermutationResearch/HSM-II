//! Live-PostgreSQL evidence for park and resume.

use super::*;
use company_os_core::wait_condition::{
    WAIT_DEADLINE_EXPIRED_CODE, WAIT_GENERATION_SUPERSEDED_CODE,
};

async fn seed(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'sensor','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, task_id)
}

async fn start_run(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn run_status(pool: &sqlx::PgPool, run_id: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn park(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    deadline: DateTime<Utc>,
) -> Result<WaitCondition, ParkError> {
    let mut tx = pool.begin().await.unwrap();
    let parked = park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::HumanApproval,
        json!({"task_id": "t-1", "decision_kind": "release"}),
        WaitSchedule::default(),
        deadline,
    )
    .await;
    if parked.is_ok() {
        tx.commit().await.unwrap();
    }
    parked
}

async fn poll_once(
    pool: &sqlx::PgPool,
    verdict: &PredicateVerdict,
    now: DateTime<Utc>,
) -> Vec<WaitDecision> {
    let mut tx = pool.begin().await.unwrap();
    let due = due_conditions_tx(&mut tx, now, 16).await.unwrap();
    let mut decisions = Vec::new();
    for condition in &due {
        decisions.push(
            apply_verdict_tx(&mut tx, condition, verdict, now)
                .await
                .unwrap(),
        );
    }
    tx.commit().await.unwrap();
    decisions
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn parking_releases_the_slot_and_a_queued_run_starts_before_resume(pool: sqlx::PgPool) {
    // The acceptance criterion: saturate the lane, park one run, and show a
    // queued run starting BEFORE the parked run resumes.
    let (company_id, task_id) = seed(&pool, "poller-slot").await;
    let first = start_run(&pool, company_id, task_id).await;

    // Lane is saturated: a second concurrent run for this task is refused.
    assert!(
        sqlx::query("INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running')")
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .is_err(),
        "the lane must be saturated before parking"
    );

    park(
        &pool,
        company_id,
        first,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .expect("park");
    assert_eq!(run_status(&pool, first).await, "deferred");

    // The queued run starts while the first is still parked.
    let second = start_run(&pool, company_id, task_id).await;
    assert_eq!(run_status(&pool, second).await, "running");
    assert_eq!(
        run_status(&pool, first).await,
        "deferred",
        "the parked run has not resumed yet"
    );

    // Park events are recorded with their phase.
    let parked_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND phase=$2",
    )
    .bind(first)
    .bind(PHASE_PARKED)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(parked_events, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_satisfied_predicate_resumes_exactly_once_per_park(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-resume").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    park(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();

    let decisions = poll_once(&pool, &PredicateVerdict::Satisfied, Utc::now()).await;
    assert_eq!(decisions, vec![WaitDecision::Resume]);
    assert_eq!(run_status(&pool, run_id).await, "running");

    // Exactly once: the condition is gone, so a second poll finds nothing and
    // cannot resume the run again.
    let again = poll_once(&pool, &PredicateVerdict::Satisfied, Utc::now()).await;
    assert!(again.is_empty(), "a resumed condition must not linger");

    let resumed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND phase=$2",
    )
    .bind(run_id)
    .bind(PHASE_RESUMED)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(resumed, 1);
    // The same durable run may park again for the next workflow frame. Its
    // immutable wait stream must continue after the prior deletion tombstone.
    park(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .expect("the resumed run parks again");
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    let projected: sqlx::types::Json<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(condition) FROM run_wait_conditions condition WHERE run_id=$1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("second live wait projection");
    let (replayed, replay_version, replay_deleted): (Option<sqlx::types::Json<Value>>, i64, bool) =
        sqlx::query_as(
            "SELECT snapshot,aggregate_version,deleted FROM company_replay_wait_condition($1,$2)",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("replay second park");
    assert_eq!(replay_version, 3);
    assert!(!replay_deleted);
    assert_eq!(replayed.expect("live replay snapshot").0, projected.0);

    let history: Vec<(
        i64,
        String,
        Option<sqlx::types::Json<Value>>,
        Option<sqlx::types::Json<Value>>,
    )> = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,from_snapshot,snapshot
                 FROM company_wait_condition_events
                WHERE company_id=$1 AND run_id=$2
                ORDER BY aggregate_version"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .expect("continuous wait history after re-park");
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].0, 1);
    assert_eq!(history[0].1, "run_wait_condition_baseline.v1");
    assert!(history[0].2.is_none());
    assert!(history[0].3.is_some());
    assert_eq!(history[1].0, 2);
    assert_eq!(history[1].1, "run_wait_condition_deleted.v1");
    assert!(history[1].2.is_some());
    assert!(history[1].3.is_none());
    assert_eq!(history[2].0, 3);
    assert_eq!(history[2].1, "run_wait_condition_changed.v1");
    assert!(history[2].2.is_none());
    assert_eq!(
        history[2].3.as_ref().map(|value| &value.0),
        Some(&projected.0)
    );

    assert_eq!(
        poll_once(&pool, &PredicateVerdict::Satisfied, Utc::now()).await,
        vec![WaitDecision::Resume]
    );
    assert_eq!(run_status(&pool, run_id).await, "running");
    assert!(
        poll_once(&pool, &PredicateVerdict::Satisfied, Utc::now())
            .await
            .is_empty(),
        "the second resumed condition must not linger"
    );

    let resumed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND phase=$2",
    )
    .bind(run_id)
    .bind(PHASE_RESUMED)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(resumed, 2);
    let (snapshot, replay_version, replay_deleted): (Option<sqlx::types::Json<Value>>, i64, bool) =
        sqlx::query_as(
            "SELECT snapshot,aggregate_version,deleted FROM company_replay_wait_condition($1,$2)",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("replay second deletion");
    assert!(snapshot.is_none());
    assert_eq!(replay_version, 4);
    assert!(replay_deleted);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_crash_between_park_and_resume_neither_double_resumes_nor_strands(pool: sqlx::PgPool) {
    // Crash injection: the run advances (a new owner appends an event) while
    // the condition sleeps. The replayed decision must decline rather than
    // re-admitting work the newer owner holds.
    let (company_id, task_id) = seed(&pool, "poller-crash").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    park(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();

    // A newer owner touches the run, advancing its generation.
    let mut tx = pool.begin().await.unwrap();
    append_sensor_event_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        "someone_else",
        None,
        json!({}),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let decisions = poll_once(&pool, &PredicateVerdict::Satisfied, Utc::now()).await;
    assert_eq!(
        decisions,
        vec![WaitDecision::Abandon {
            error_code: WAIT_GENERATION_SUPERSEDED_CODE
        }],
        "a superseded run must not resume even on a satisfied predicate"
    );

    // Not stranded either: the condition is cleared, so nothing sleeps forever.
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM run_wait_conditions WHERE run_id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 0, "an abandoned condition must not strand");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_failing_predicate_reschedules_under_backoff_without_resuming(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-backoff").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    park(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();

    let now = Utc::now();
    let decisions = poll_once(
        &pool,
        &PredicateVerdict::EvaluationFailed {
            reason: "probe exploded".into(),
        },
        now,
    )
    .await;
    assert!(matches!(
        decisions.as_slice(),
        [WaitDecision::Reschedule { .. }]
    ));
    assert_eq!(
        run_status(&pool, run_id).await,
        "deferred",
        "a broken predicate must never resume the run"
    );

    // Now it is sleeping: the same poll at the same instant finds nothing due,
    // which is what stops a broken predicate hot-looping.
    assert!(poll_once(&pool, &PredicateVerdict::Pending, now)
        .await
        .is_empty());

    // And no event was written for the reschedule, or the generation would
    // advance and the condition would abandon itself next tick.
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(events, 1, "only the park event exists");

    let count: i32 =
        sqlx::query_scalar("SELECT evaluation_count FROM run_wait_conditions WHERE run_id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn passing_the_deadline_ends_the_run_with_a_distinct_error_code(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-deadline").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    let deadline = Utc::now() + chrono::Duration::seconds(30);
    park(&pool, company_id, run_id, task_id, deadline)
        .await
        .unwrap();

    // Evaluate past the deadline with an unsatisfied predicate.
    let decisions = poll_once(
        &pool,
        &PredicateVerdict::Pending,
        deadline + chrono::Duration::seconds(1),
    )
    .await;
    assert_eq!(
        decisions,
        vec![WaitDecision::ExpireDeadline {
            error_code: WAIT_DEADLINE_EXPIRED_CODE
        }],
        "a passed deadline must terminate rather than hang"
    );
    assert_eq!(run_status(&pool, run_id).await, "error");

    let code: Option<String> = sqlx::query_scalar(
        "SELECT error_code FROM run_execution_events WHERE run_id=$1 AND phase=$2",
    )
    .bind(run_id)
    .bind(PHASE_EXPIRED)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(code.as_deref(), Some(WAIT_DEADLINE_EXPIRED_CODE));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn expired_wait_frame_lookup_needs_only_runtime_select_privilege(pool: sqlx::PgPool) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .unwrap();

    let lookup = sqlx::query_as::<_, (Uuid, String)>(EXPIRED_WAIT_FRAME_LOOKUP_SQL)
        .bind(Uuid::nil())
        .bind(Uuid::nil())
        .bind(Uuid::nil())
        .fetch_optional(&mut *tx)
        .await;

    assert!(
        lookup.is_ok(),
        "the caller-side lookup must stay within runtime SELECT authority; the governed transition function owns the row lock: {lookup:?}"
    );
    tx.rollback().await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn only_a_running_run_can_be_parked(pool: sqlx::PgPool) {
    // Fails closed: a run that is not running has no slot to release, and
    // forcing it into 'deferred' from an unknown state could park a settling
    // run forever.
    let (company_id, task_id) = seed(&pool, "poller-not-running").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    sqlx::query("UPDATE agent_runs SET status='error', finished_at=now() WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

    assert!(matches!(
        park(
            &pool,
            company_id,
            run_id,
            task_id,
            Utc::now() + chrono::Duration::hours(1)
        )
        .await,
        Err(ParkError::RunNotRunning)
    ));
    assert_eq!(run_status(&pool, run_id).await, "error");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_pending_rejects_sensor_event_without_event_or_sequence_side_effect(
    pool: sqlx::PgPool,
) {
    let (company_id, task_id) = seed(&pool, "poller-settlement-pending").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let result = append_sensor_event_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        "settlement_probe",
        None,
        json!({"probe": true}),
    )
    .await;
    assert!(matches!(
        result,
        Err(sqlx::Error::Protocol(ref code))
            if code == "run_events_settlement_pending"
    ));
    tx.commit().await.unwrap();

    let state: (i64, i64) = sqlx::query_as(
        r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                  (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, (0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_task_state_sensor_resumes_only_once_the_task_reaches_the_state(pool: sqlx::PgPool) {
    // End-to-end through poll_tick: real evaluation against the ledger, not an
    // injected verdict. The run must stay parked until the watched task
    // actually reaches one of the declared states.
    let (company_id, task_id) = seed(&pool, "poller-e2e").await;
    let watched: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'watched','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id = start_run(&pool, company_id, task_id).await;

    let mut tx = pool.begin().await.unwrap();
    park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::TaskReachesState,
        json!({"task_id": watched.to_string(), "states": ["done"]}),
        WaitSchedule::default(),
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Watched task is still open, so the sensor holds.
    let decisions = poll_tick(&pool, Utc::now(), 16).await.unwrap();
    assert!(matches!(
        decisions.as_slice(),
        [WaitDecision::Reschedule { .. }]
    ));
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    // It reaches the declared state; the next due tick resumes it.
    sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(watched)
        .execute(&pool)
        .await
        .unwrap();
    let later = Utc::now() + chrono::Duration::hours(1);
    let decisions = poll_tick(&pool, later, 16).await.unwrap();
    assert_eq!(decisions, vec![WaitDecision::Resume]);
    assert_eq!(run_status(&pool, run_id).await, "running");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_predicate_with_no_evaluator_in_this_lane_fails_closed(pool: sqlx::PgPool) {
    // http_probe needs egress policy this lane does not own. It must reschedule
    // as unevaluable, never resume on a permissive default.
    let (company_id, task_id) = seed(&pool, "poller-no-evaluator").await;
    let run_id = start_run(&pool, company_id, task_id).await;

    let mut tx = pool.begin().await.unwrap();
    park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::HttpProbe,
        json!({"url": "https://ci.example.com/status"}),
        WaitSchedule::default(),
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let decisions = poll_tick(&pool, Utc::now(), 16).await.unwrap();
    assert!(matches!(
        decisions.as_slice(),
        [WaitDecision::Reschedule { .. }]
    ));
    assert_eq!(
        run_status(&pool, run_id).await,
        "deferred",
        "an unevaluable predicate must never release the run"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_probe_host_outside_the_egress_allowlist_is_refused(pool: sqlx::PgPool) {
    // The probe evaluator authorizes against the company's EXISTING web-run
    // egress allowlist. With no policy row configured the default is deny, so
    // a parked run cannot be used to reach an unapproved endpoint.
    let (company_id, task_id) = seed(&pool, "poller-egress-deny").await;
    let run_id = start_run(&pool, company_id, task_id).await;

    let mut tx = pool.begin().await.unwrap();
    let due_after_park = park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::HttpProbe,
        json!({"url": "https://not-approved.example.com/status"}),
        WaitSchedule::default(),
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    let due = due_conditions_tx(&mut tx, Utc::now(), 16).await.unwrap();
    let verdict = evaluate_condition_tx(&mut tx, &due[0]).await.unwrap();
    tx.commit().await.unwrap();
    match verdict {
        PredicateVerdict::EvaluationFailed { reason } => assert!(
            reason.contains("not in the company egress allowlist"),
            "{reason}"
        ),
        other => panic!("an unapproved host must be refused, got {other:?}"),
    }
    assert_eq!(due_after_park.predicate, WaitPredicateKind::HttpProbe);

    // Now approve the host: authorization passes and the refusal changes to
    // the transport gap, proving the allowlist check is what refused before.
    sqlx::query(
        "INSERT INTO company_web_run_egress_policy(company_id, conversation_egress_consent, allowed_domains, updated_by) \
         VALUES($1, false, ARRAY['not-approved.example.com'], 'test')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let due = due_conditions_tx(&mut tx, Utc::now(), 16).await.unwrap();
    let verdict = evaluate_condition_tx(&mut tx, &due[0]).await.unwrap();
    tx.commit().await.unwrap();
    // Authorization now CLEARS, so the failure moves past the allowlist to the
    // transport (the host does not resolve). The reason changing from an
    // allowlist refusal to a request failure is what proves the allowlist was
    // the thing refusing before, rather than something incidental.
    match verdict {
        PredicateVerdict::EvaluationFailed { reason } => {
            assert!(
                reason.contains("probe request failed"),
                "an approved host must clear authorization, got {reason}"
            );
            assert!(
                !reason.contains("egress allowlist"),
                "the allowlist must no longer be the refusal, got {reason}"
            );
        }
        other => panic!("an unreachable host must not resume the run, got {other:?}"),
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_parked_run_is_not_double_dispatched_and_its_task_is_not_reaped(pool: sqlx::PgPool) {
    // Two guards in http_api.rs ask "does this task already have a live run?"
    // by testing status='running'. A parked run is live but not running, so
    // without 'deferred' in those guards the auto-dispatcher would start a
    // competing run and the stuck-task reaper would reset the task to 'open',
    // orphaning the run that is waiting on its predicate.
    let (company_id, task_id) = seed(&pool, "poller-no-double-dispatch").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    park(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    // The dispatcher's liveness guard must still see the task as occupied.
    let occupied: bool = sqlx::query_scalar(
        r#"SELECT EXISTS (
             SELECT 1 FROM agent_runs ar
             WHERE ar.company_id=$1 AND ar.task_id=$2
               AND ar.status IN ('running','deferred')
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(occupied, "a parked run must still occupy its task");

    // And the guard that only knew 'running' would have said otherwise, which
    // is exactly the bug this pins.
    let running_only: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_runs ar WHERE ar.company_id=$1 AND ar.task_id=$2 AND ar.status='running')",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        !running_only,
        "the old running-only guard misses a parked run, which is why it was widened"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_workspace_artifact_sensor_sees_the_file_and_refuses_a_symlink_escape(
    pool: sqlx::PgPool,
) {
    let (company_id, task_id) = seed(&pool, "poller-artifact").await;
    let home = std::env::temp_dir().join(format!("hsm-wait-{}", Uuid::new_v4()));
    std::fs::create_dir_all(home.join("build")).unwrap();
    sqlx::query("UPDATE companies SET hsmii_home=$2 WHERE id=$1")
        .bind(company_id)
        .bind(home.to_string_lossy().to_string())
        .execute(&pool)
        .await
        .unwrap();

    async fn park_on(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        task_id: Uuid,
        path: &str,
    ) -> PredicateVerdict {
        {
            let run_id = start_run(pool, company_id, task_id).await;
            let mut tx = pool.begin().await.unwrap();
            park_run_tx(
                &mut tx,
                company_id,
                run_id,
                Some(task_id),
                WaitPredicateKind::WorkspaceArtifact,
                json!({ "path": path }),
                WaitSchedule::default(),
                Utc::now() + chrono::Duration::hours(1),
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            let mut tx = pool.begin().await.unwrap();
            let due = due_conditions_tx(&mut tx, Utc::now(), 16).await.unwrap();
            let verdict = evaluate_condition_tx(&mut tx, due.last().unwrap())
                .await
                .unwrap();
            tx.commit().await.unwrap();
            sqlx::query("UPDATE agent_runs SET status='error', finished_at=now() WHERE id=$1")
                .bind(run_id)
                .execute(pool)
                .await
                .unwrap();
            sqlx::query("DELETE FROM run_wait_conditions WHERE run_id=$1")
                .bind(run_id)
                .execute(pool)
                .await
                .unwrap();
            verdict
        }
    }

    // Absent -> Pending, present -> Satisfied.
    assert_eq!(
        park_on(&pool, company_id, task_id, "build/report.json").await,
        PredicateVerdict::Pending
    );
    std::fs::write(home.join("build/report.json"), b"{}").unwrap();
    assert_eq!(
        park_on(&pool, company_id, task_id, "build/report.json").await,
        PredicateVerdict::Satisfied
    );

    // The case the string check CANNOT catch: a symlink inside the workspace
    // pointing out of it. The declared path has no '..' at all, so parse()
    // accepts it; only canonicalisation refuses it.
    #[cfg(unix)]
    {
        let outside = std::env::temp_dir().join(format!("hsm-outside-{}", Uuid::new_v4()));
        std::fs::write(&outside, b"secret").unwrap();
        std::os::unix::fs::symlink(&outside, home.join("build/escape.json")).unwrap();
        match park_on(&pool, company_id, task_id, "build/escape.json").await {
            PredicateVerdict::EvaluationFailed { reason } => assert!(
                reason.contains("workspace containment"),
                "a symlink escape must be refused, got {reason}"
            ),
            other => panic!("a symlink escape must not be observable, got {other:?}"),
        }
        let _ = std::fs::remove_file(&outside);
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// Minimal one-shot HTTP responder on localhost, so the probe transport is
/// tested deterministically without reaching the network.
async fn spawn_probe_endpoint(status_line: &'static str) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(format!("{status_line}\r\nContent-Length: 0\r\n\r\n").as_bytes())
                .await;
            let _ = socket.flush().await;
        }
    });
    (format!("http://127.0.0.1:{port}/status"), handle)
}

async fn probe_verdict(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    args: serde_json::Value,
) -> PredicateVerdict {
    let run_id = start_run(pool, company_id, task_id).await;
    let mut tx = pool.begin().await.unwrap();
    park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::HttpProbe,
        args,
        WaitSchedule::default(),
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    let due = due_conditions_tx(&mut tx, Utc::now(), 16).await.unwrap();
    let verdict = evaluate_condition_tx(&mut tx, due.last().unwrap())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("DELETE FROM run_wait_conditions WHERE run_id=$1")
        .bind(run_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE agent_runs SET status='error', finished_at=now() WHERE id=$1")
        .bind(run_id)
        .execute(pool)
        .await
        .unwrap();
    verdict
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn the_probe_transport_resolves_status_against_a_real_endpoint(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-probe-transport").await;
    sqlx::query(
        "INSERT INTO company_web_run_egress_policy(company_id, conversation_egress_consent, allowed_domains, updated_by) \
         VALUES($1, false, ARRAY['127.0.0.1'], 'test')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    // 200 with no expectation declared -> any 2xx satisfies.
    let (url, server) = spawn_probe_endpoint("HTTP/1.1 200 OK").await;
    assert_eq!(
        probe_verdict(&pool, company_id, task_id, json!({ "url": url })).await,
        PredicateVerdict::Satisfied
    );
    server.abort();

    // 503 -> the endpoint answered but is not ready. Pending, not a failure:
    // a wrong status is "not yet", not a broken probe.
    let (url, server) = spawn_probe_endpoint("HTTP/1.1 503 Service Unavailable").await;
    assert_eq!(
        probe_verdict(&pool, company_id, task_id, json!({ "url": url })).await,
        PredicateVerdict::Pending
    );
    server.abort();

    // An explicit expect_status must match exactly.
    let (url, server) = spawn_probe_endpoint("HTTP/1.1 204 No Content").await;
    assert_eq!(
        probe_verdict(
            &pool,
            company_id,
            task_id,
            json!({ "url": url, "expect_status": 204 })
        )
        .await,
        PredicateVerdict::Satisfied
    );
    server.abort();

    // Nothing listening -> transport failure reschedules under backoff and
    // never releases the run.
    let dead = "http://127.0.0.1:1/status";
    match probe_verdict(
        &pool,
        company_id,
        task_id,
        json!({ "url": dead, "timeout_ms": 1000 }),
    )
    .await
    {
        PredicateVerdict::EvaluationFailed { reason } => {
            assert!(reason.contains("probe request failed"), "{reason}")
        }
        other => panic!("a dead endpoint must not resume the run, got {other:?}"),
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_park_request_cannot_reach_another_agents_or_another_tenants_run(pool: sqlx::PgPool) {
    // The security property behind park_own_run_tx. A company tool receives
    // run_id as a caller-supplied parameter, so without this binding any agent
    // could park any run it can name — and parking releases a worker slot,
    // which makes that a denial-of-service primitive across tenants.
    let (company_a, task_a) = seed(&pool, "park-owner-a").await;
    let (company_b, task_b) = seed(&pool, "park-owner-b").await;

    async fn agent(pool: &sqlx::PgPool, company: Uuid, name: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,$2,'worker') RETURNING id",
        )
        .bind(company)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
    }
    let owner = agent(&pool, company_a, "owner").await;
    let other = agent(&pool, company_a, "other").await;
    let foreign = agent(&pool, company_b, "foreign").await;

    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,company_agent_id,status) VALUES($1,$2,$3,'running') RETURNING id",
    )
    .bind(company_a)
    .bind(task_a)
    .bind(owner)
    .fetch_one(&pool)
    .await
    .unwrap();

    async fn attempt(
        pool: &sqlx::PgPool,
        company: Uuid,
        agent_id: Uuid,
        run: Uuid,
    ) -> Result<WaitCondition, ParkError> {
        let mut tx = pool.begin().await.unwrap();
        let result = park_own_run_tx(
            &mut tx,
            company,
            agent_id,
            run,
            WaitPredicateKind::HumanApproval,
            json!({"task_id": "t-1", "decision_kind": "release"}),
            WaitSchedule::default(),
            Utc::now() + chrono::Duration::hours(1),
        )
        .await;
        if result.is_ok() {
            tx.commit().await.unwrap();
        }
        result
    }

    // A different agent in the SAME company cannot park it.
    assert!(matches!(
        attempt(&pool, company_a, other, run_id).await,
        Err(ParkError::NotOwned)
    ));
    // Nor can an agent in another tenant, even naming the exact run id.
    assert!(matches!(
        attempt(&pool, company_b, foreign, run_id).await,
        Err(ParkError::NotOwned)
    ));
    // Nor does the owner's id work against the wrong company.
    assert!(matches!(
        attempt(&pool, company_b, owner, run_id).await,
        Err(ParkError::NotOwned)
    ));
    assert_eq!(
        run_status(&pool, run_id).await,
        "running",
        "no refused attempt may have parked the run"
    );

    // The actual owner succeeds.
    assert!(attempt(&pool, company_a, owner, run_id).await.is_ok());
    assert_eq!(run_status(&pool, run_id).await, "deferred");
    let _ = task_b;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn the_owner_park_to_poller_resume_seam_holds_end_to_end(pool: sqlx::PgPool) {
    // Each layer is tested in isolation above; this covers the SEAM between
    // them, which is where a park that an owner requested could fail to be
    // picked up by the poller — a run parked forever with nobody resuming it.
    let (company_id, task_id) = seed(&pool, "seam-park-resume").await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role) VALUES($1,'owner','worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let watched: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'watched','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,company_agent_id,status) VALUES($1,$2,$3,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    // The owner parks through the ownership-bound entry point the route uses.
    let mut tx = pool.begin().await.unwrap();
    park_own_run_tx(
        &mut tx,
        company_id,
        agent_id,
        run_id,
        WaitPredicateKind::TaskReachesState,
        json!({"task_id": watched.to_string(), "states": ["done"]}),
        WaitSchedule::default(),
        Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .expect("the owner may park its own run");
    tx.commit().await.unwrap();
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    // The supervised poller — not the test — picks it up and holds it.
    assert!(matches!(
        poll_tick(&pool, Utc::now(), 16).await.unwrap().as_slice(),
        [WaitDecision::Reschedule { .. }]
    ));
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    // The awaited condition becomes true, and the next due tick resumes it.
    sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(watched)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        poll_tick(&pool, Utc::now() + chrono::Duration::hours(1), 16)
            .await
            .unwrap(),
        vec![WaitDecision::Resume]
    );
    assert_eq!(run_status(&pool, run_id).await, "running");

    // The run's own history records the whole arc, in order, with phases set.
    let phases: Vec<String> = sqlx::query_scalar(
        "SELECT phase FROM run_execution_events WHERE run_id=$1 AND phase IS NOT NULL ORDER BY event_seq",
    )
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(phases, vec![PHASE_PARKED, PHASE_RESUMED]);
}

async fn park_operator_hold(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    deadline: DateTime<Utc>,
) -> WaitCondition {
    let mut tx = pool.begin().await.unwrap();
    let parked = park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::OperatorRelease,
        json!({"reason": "hold for review"}),
        WaitSchedule::default(),
        deadline,
    )
    .await
    .expect("park operator hold");
    tx.commit().await.unwrap();
    parked
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unavailable_operator_pause_is_refused_receipted_and_non_mutating(pool: sqlx::PgPool) {
    use super::super::work_package_governance::{hash_principal_token, PRINCIPAL_TOKEN_HEADER};
    use axum::extract::{Extension, Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::Json;

    let (company_id, task_id) = seed(&pool, "poller-pause-refusal").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'pause-operator','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("pause operator");
    let token = "hsm_pt_pause_refusal";
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'pause-operator',$2,'test','company_agent',$3)",
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .bind(principal_id)
    .execute(&pool)
    .await
    .expect("pause operator token");
    let mut headers = HeaderMap::new();
    headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
    headers.insert("Idempotency-Key", "pause-refusal-once".parse().unwrap());
    let state = crate::console::ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-pause-refusal"),
        Some(pool.clone()),
    );

    let error = post_pause_run(
        State(state),
        Path((company_id, run_id)),
        headers,
        Extension(super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "pause-operator".into(),
            platform_authority: false,
        }),
        Json(PauseRunBody {
            reason: Some("hold for operator review".into()),
            deadline_ms: None,
        }),
    )
    .await
    .expect_err("pause must refuse until cooperative yield exists");
    assert_eq!(error.0, StatusCode::CONFLICT);
    assert_eq!(error.1["error"], "pause_pending_worker_yield");
    assert_eq!(run_status(&pool, run_id).await, "running");

    let idempotency_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM request_idempotency WHERE company_id=$1 AND scope='agent_run_pause' AND idempotency_key='pause-refusal-once'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count rolled-back pause idempotency rows");
    assert_eq!(idempotency_count, 0);
    let (actor, payload): (String, serde_json::Value) = sqlx::query_as(
        "SELECT actor,payload FROM governance_events WHERE company_id=$1 AND action='agent_run_pause_refused' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("pause refusal receipt");
    assert_eq!(actor, "pause-operator");
    assert_eq!(payload["reason"], "pause_pending_worker_yield");
    assert_eq!(payload["http_status"], StatusCode::CONFLICT.as_u16());
}

/// Poll with the REAL evaluator, unlike [`poll_once`]'s injected verdict:
/// the operator-release verdict must come from the condition's own args.
async fn poll_evaluated(pool: &sqlx::PgPool, now: DateTime<Utc>) -> Vec<WaitDecision> {
    let mut tx = pool.begin().await.unwrap();
    let due = due_conditions_tx(&mut tx, now, 16).await.unwrap();
    let mut decisions = Vec::new();
    for condition in &due {
        let verdict = evaluate_condition_tx(&mut tx, condition).await.unwrap();
        decisions.push(
            apply_verdict_tx(&mut tx, condition, &verdict, now)
                .await
                .unwrap(),
        );
    }
    tx.commit().await.unwrap();
    decisions
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_operator_hold_parks_until_released_then_resumes_through_the_poller(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-hold").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    park_operator_hold(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await;

    // Unreleased: the hold stays parked under backoff.
    let pending = poll_evaluated(&pool, Utc::now()).await;
    assert!(
        matches!(pending.as_slice(), [WaitDecision::Reschedule { .. }]),
        "an unreleased hold must reschedule, got {pending:?}"
    );
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    // Release records on the condition row, appends NO run event, and is
    // single-shot: a second release finds no live hold.
    let mut tx = pool.begin().await.unwrap();
    release_operator_hold_tx(
        &mut tx,
        company_id,
        run_id,
        "operator@acme",
        Some("reviewed"),
        Utc::now(),
    )
    .await
    .expect("release the hold");
    let second = release_operator_hold_tx(
        &mut tx,
        company_id,
        run_id,
        "operator@acme",
        None,
        Utc::now(),
    )
    .await;
    assert!(matches!(second, Err(ReleaseError::NoOperatorHold)));
    tx.commit().await.unwrap();

    let resumed = poll_evaluated(&pool, Utc::now()).await;
    assert_eq!(resumed, vec![WaitDecision::Resume]);
    assert_eq!(run_status(&pool, run_id).await, "running");

    // The resume event carries the release evidence.
    let payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM run_execution_events WHERE run_id=$1 AND phase=$2")
            .bind(run_id)
            .bind(PHASE_RESUMED)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(payload["hold"]["released_by"], json!("operator@acme"));
    assert_eq!(payload["hold"]["reason"], json!("hold for review"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_expired_operator_hold_resumes_instead_of_failing(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-hold-expiry").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    park_operator_hold(
        &pool,
        company_id,
        run_id,
        task_id,
        Utc::now() + chrono::Duration::hours(1),
    )
    .await;

    // Two hours later the deadline has passed and no release was recorded.
    let decisions = poll_evaluated(&pool, Utc::now() + chrono::Duration::hours(2)).await;
    assert!(
        matches!(
            decisions.as_slice(),
            [WaitDecision::ResumeExpiredHold { .. }]
        ),
        "an expired hold must resume, got {decisions:?}"
    );
    assert_eq!(
        run_status(&pool, run_id).await,
        "running",
        "a hold is a pause, not a delayed kill"
    );
    let finished: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT finished_at FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(finished, None, "an expired hold must not settle the run");
    let expired_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND phase=$2",
    )
    .bind(run_id)
    .bind(PHASE_HOLD_EXPIRED)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(expired_events, 1);
}

/// Record an approval request for `task_id`, decided (approved) when
/// `decided` is set.
async fn approval_request(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    decision_kind: &str,
    decided: bool,
    expires_in: chrono::Duration,
) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_approval_requests
             (company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
              status,requested_by,decided_by,decided_at,expires_at)
           VALUES($1,'workflow','high',$2,'task',$3,
                  CASE WHEN $4 THEN 'approved' ELSE 'pending' END,'producer',
                  CASE WHEN $4 THEN 'operator:alice' END,
                  CASE WHEN $4 THEN clock_timestamp() END,
                  clock_timestamp() + ($5::bigint * interval '1 second'))
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(decision_kind)
    .bind(task_id.to_string())
    .bind(decided)
    .bind(expires_in.num_seconds())
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn park_on_approval(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    args: Value,
) {
    let mut tx = pool.begin().await.unwrap();
    park_run_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        WaitPredicateKind::HumanApproval,
        args,
        WaitSchedule::default(),
        Utc::now() + chrono::Duration::hours(2),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_pinned_approval_wait_ignores_an_earlier_approval_of_the_same_kind(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-pinned-approval").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    let hour = chrono::Duration::hours(1);
    // A previous attempt of the same workflow node was approved.
    approval_request(&pool, company_id, task_id, "workflow:gate", true, hour).await;
    let current = approval_request(&pool, company_id, task_id, "workflow:gate", false, hour).await;
    park_on_approval(
        &pool,
        company_id,
        run_id,
        task_id,
        json!({
            "task_id": task_id.to_string(),
            "decision_kind": "workflow:gate",
            "approval_request_id": current,
        }),
    )
    .await;

    let decisions = poll_tick(&pool, Utc::now(), 16).await.unwrap();
    assert!(
        matches!(decisions.as_slice(), [WaitDecision::Reschedule { .. }]),
        "the earlier approval must not release this attempt: {decisions:?}"
    );
    assert_eq!(run_status(&pool, run_id).await, "deferred");

    sqlx::query(
        "UPDATE company_approval_requests SET status='approved',decided_by='operator:alice',decided_at=clock_timestamp() WHERE id=$1",
    )
    .bind(current)
    .execute(&pool)
    .await
    .unwrap();
    let decisions = poll_tick(&pool, Utc::now() + hour, 16).await.unwrap();
    assert_eq!(decisions, vec![WaitDecision::Resume]);
    assert_eq!(run_status(&pool, run_id).await, "running");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn an_approval_decided_after_its_request_lapsed_does_not_resume(pool: sqlx::PgPool) {
    let (company_id, task_id) = seed(&pool, "poller-lapsed-approval").await;
    let run_id = start_run(&pool, company_id, task_id).await;
    // Approved now, but its request window closed an hour ago.
    approval_request(
        &pool,
        company_id,
        task_id,
        "release",
        true,
        -chrono::Duration::hours(1),
    )
    .await;
    park_on_approval(
        &pool,
        company_id,
        run_id,
        task_id,
        json!({"task_id": task_id.to_string(), "decision_kind": "release"}),
    )
    .await;

    let decisions = poll_tick(&pool, Utc::now(), 16).await.unwrap();
    assert!(
        matches!(decisions.as_slice(), [WaitDecision::Reschedule { .. }]),
        "{decisions:?}"
    );
    assert_eq!(run_status(&pool, run_id).await, "deferred");
}
