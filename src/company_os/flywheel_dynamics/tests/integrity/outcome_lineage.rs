//! Database-backed decision-to-terminal-settlement lineage matrix.

use super::*;
use crate::company_os::{
    bead_correlation::{link_bead_to_task, stamp_completion},
    bead_outbox::{
        begin_execution, prepare, settle_execution, ExecutionObservation, Operation, PrepareRequest,
    },
    task_terminal_settlement::{
        break_glass_task_terminal_tx, TerminalBreakGlassRequest, TerminalTaskState,
    },
};
use chrono::{DateTime, Duration, Utc};

pub(super) type OutcomeDetail = (
    String,
    String,
    Option<f64>,
    bool,
    bool,
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
);

pub(super) async fn database_now(pool: &PgPool) -> DateTime<Utc> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .unwrap()
}

pub(super) async fn company_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid, ConsoleState) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Outcome boundary','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let state = ConsoleState::new(format!("/tmp/{slug}").into(), Some(pool.clone()));
    (company_id, task_id, state)
}

pub(super) async fn applied_claim(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    key: &str,
    applied_at: DateTime<Utc>,
    decision_key: Option<&str>,
) -> Uuid {
    guided_claim_with_event(
        pool,
        company_id,
        task_id,
        bead_id,
        key,
        applied_at,
        decision_key,
        "applied",
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn guided_claim_with_event(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    key: &str,
    applied_at: DateTime<Utc>,
    decision_key: Option<&str>,
    event_kind: &str,
) -> Uuid {
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'test','claim_fixture','task',$2,'{}') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let operation_id = super::super::settled_outbox_fixture(
        pool,
        company_id,
        task_id,
        bead_id,
        "claim",
        key,
        &format!("hash-{key}"),
        receipt_id,
        event_kind,
        applied_at,
    )
    .await;
    if let Some(decision_key) = decision_key {
        let decision_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_flywheel_selection_decisions WHERE company_id=$1 AND idempotency_key=$2",
        )
        .bind(company_id)
        .bind(decision_key)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) VALUES($1,$2,$3)")
            .bind(decision_id).bind(company_id).bind(operation_id).execute(pool).await.unwrap();
    }
    operation_id
}

pub(super) async fn outcome_detail(
    pool: &PgPool,
    company_id: Uuid,
    decision_key: &str,
    as_of: DateTime<Utc>,
) -> OutcomeDetail {
    sqlx::query_as(
        r#"SELECT outcome_state,outcome_reason,score,scorable,censored,
                  claim_operation_id,run_id,terminal_receipt_id
             FROM company_flywheel_exploration_outcomes($1,$2)
            WHERE exploration_decision_id=(
                SELECT exploration.id
                  FROM company_flywheel_exploration_decisions exploration
                  JOIN company_flywheel_selection_decisions selection
                    ON selection.company_id=exploration.company_id
                   AND selection.id=exploration.selection_decision_id
                 WHERE selection.company_id=$1 AND selection.idempotency_key=$3
            )"#,
    )
    .bind(company_id)
    .bind(as_of)
    .bind(decision_key)
    .fetch_one(pool)
    .await
    .unwrap()
}

pub(super) async fn authoritative_run(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    status: &str,
) -> Uuid {
    let mut tx = pool.begin().await.unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,finished_at)
           VALUES($1,$2,$3,'hsm',CASE WHEN $3 IN ('running','settlement_pending')
                                      THEN NULL ELSE clock_timestamp() END)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    crate::company_os::flywheel_outcome_lineage::bind_authoritative_run_tx(
        &mut tx, company_id, task_id, run_id,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    run_id
}

pub(super) async fn definitive_success(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    key: &str,
) -> Uuid {
    link_bead_to_task(pool, company_id, bead_id, task_id, "test", "outcome-worker")
        .await
        .unwrap();
    let run_id = authoritative_run(pool, company_id, task_id, "settlement_pending").await;
    stamp_completion(pool, company_id, bead_id, run_id, "outcome-worker")
        .await
        .unwrap();
    sqlx::query(
        "UPDATE tasks SET state='close_pending',terminal_run_id=$3 WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .execute(pool)
    .await
    .unwrap();
    let (close, created) = prepare(
        pool,
        PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: Some(run_id),
            operation: Operation::Close,
            idempotency_key: key,
            actor: "outcome-worker",
        },
    )
    .await
    .unwrap();
    assert!(created);
    begin_execution(
        pool,
        company_id,
        close.id,
        &format!("execution-{key}"),
        "outcome-test",
        "v1",
    )
    .await
    .unwrap();
    let (settled, recorded) = settle_execution(
        pool,
        company_id,
        close.id,
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("closed".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: Some("b".repeat(64)),
        },
    )
    .await
    .unwrap();
    assert!(recorded);
    assert_eq!(settled.status, "applied");
    run_id
}

#[allow(clippy::too_many_arguments)]
async fn completion(
    pool: &PgPool,
    company_id: Uuid,
    correlation_task_id: Uuid,
    run_task_id: Uuid,
    bead_id: &str,
    correlation_outcome: &str,
    run_status: &str,
    started_at: DateTime<Utc>,
    completed_at: DateTime<Utc>,
) {
    sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,phase,provenance,created_by) VALUES($1,$2,$3,'linked','test','test') ON CONFLICT DO NOTHING")
        .bind(company_id).bind(bead_id).bind(correlation_task_id).execute(pool).await.unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,started_at,finished_at) VALUES($1,$2,$3,$4,$5) RETURNING id",
    ).bind(company_id).bind(run_task_id).bind(run_status).bind(started_at).bind(completed_at)
     .fetch_one(pool).await.unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,created_at) VALUES($1,'test','completion_fixture','task',$2,'{}',$3) RETURNING id",
    ).bind(company_id).bind(correlation_task_id.to_string()).bind(completed_at)
     .fetch_one(pool).await.unwrap();
    sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by,created_at) VALUES($1,$2,$3,$4,$5,'completed',$6,'test','test',$7)")
        .bind(company_id).bind(bead_id).bind(correlation_task_id).bind(run_id).bind(receipt_id)
        .bind(correlation_outcome).bind(completed_at).execute(pool).await.unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn later_direct_claim_closes_flywheel_decision_window(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-direct-boundary").await;
    link_bead_to_task(
        &pool,
        company_id,
        "bead-selected",
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "selected")
            .await
            .0,
        StatusCode::OK
    );
    let base = database_now(&pool).await;
    guided_claim_with_event(
        &pool,
        company_id,
        task_id,
        "bead-selected",
        "selected-op",
        base,
        Some("selected"),
        "applied",
    )
    .await;
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-direct-supersession",
        "direct-op",
        base + Duration::microseconds(1),
        None,
    )
    .await;
    completion(
        &pool,
        company_id,
        task_id,
        task_id,
        "bead-selected",
        "success",
        "success",
        base + Duration::microseconds(2),
        base + Duration::microseconds(3),
    )
    .await;

    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(outcomes.positive_observed, 0);
    assert_eq!(
        outcomes.missing_censored, 1,
        "direct claim must close prior Flywheel window"
    );
    let detail = outcome_detail(&pool, company_id, "selected", database_now(&pool).await).await;
    assert_eq!(detail.0, "censored");
    assert_eq!(detail.1, "claim_superseded_by_later_ledger_operation");
    assert_eq!(detail.2, None);
    assert!(!detail.3 && detail.4);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn generic_completions_never_replace_exact_run_and_terminal_receipt_lineage(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-settlement-order").await;
    assert_eq!(
        post_selection(state.clone(), company_id, task_id, "ledger-first")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        post_selection(state, company_id, task_id, "ledger-second")
            .await
            .0,
        StatusCode::OK
    );
    let base = database_now(&pool).await;
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-late",
        "ledger-first-op",
        base + Duration::microseconds(2),
        Some("ledger-first"),
    )
    .await;
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-early",
        "ledger-second-op",
        base + Duration::microseconds(1),
        Some("ledger-second"),
    )
    .await;
    completion(
        &pool,
        company_id,
        task_id,
        task_id,
        "bead-early",
        "success",
        "success",
        base + Duration::microseconds(3),
        base + Duration::microseconds(4),
    )
    .await;
    completion(
        &pool,
        company_id,
        task_id,
        task_id,
        "bead-late",
        "error",
        "error",
        base + Duration::microseconds(5),
        base + Duration::microseconds(6),
    )
    .await;

    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(
        (outcomes.positive_observed, outcomes.negative_observed),
        (0, 0)
    );
    assert_eq!(outcomes.pending_censored, 1);
    assert_eq!(outcomes.explicit_censored, 1);
    assert_eq!(outcomes.ambiguous_censored, 0);
    assert_eq!(outcomes.missing_censored, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn completion_requires_matching_run_task_and_outcome(pool: PgPool) {
    let (company_id, first_task, state) = company_task(&pool, "dynamics-run-consistency").await;
    let second_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Second','open',2) RETURNING id",
    ).bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(
        post_selection(state.clone(), company_id, first_task, "task-mismatch")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        post_selection(state, company_id, second_task, "outcome-mismatch")
            .await
            .0,
        StatusCode::OK
    );
    let base = database_now(&pool).await;
    applied_claim(
        &pool,
        company_id,
        first_task,
        "bead-task",
        "task-op",
        base,
        Some("task-mismatch"),
    )
    .await;
    applied_claim(
        &pool,
        company_id,
        second_task,
        "bead-outcome",
        "outcome-op",
        base,
        Some("outcome-mismatch"),
    )
    .await;
    completion(
        &pool,
        company_id,
        first_task,
        second_task,
        "bead-task",
        "success",
        "success",
        base + Duration::seconds(1),
        base + Duration::seconds(2),
    )
    .await;
    completion(
        &pool,
        company_id,
        second_task,
        second_task,
        "bead-outcome",
        "success",
        "error",
        base + Duration::seconds(1),
        base + Duration::seconds(2),
    )
    .await;

    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(
        (outcomes.positive_observed, outcomes.negative_observed),
        (0, 0)
    );
    assert_eq!(outcomes.missing_censored, 2);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_terminal_receipt_is_the_only_positive_outcome(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-definitive").await;
    let bead_id = "bead-definitive";
    link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "definitive")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "definitive-claim",
        database_now(&pool).await,
        Some("definitive"),
    )
    .await;
    let run_id = definitive_success(&pool, company_id, task_id, bead_id, "definitive-close").await;

    let detail = outcome_detail(&pool, company_id, "definitive", database_now(&pool).await).await;
    assert_eq!(
        (detail.0.as_str(), detail.1.as_str()),
        ("mature", "definitive_terminal_settlement")
    );
    assert_eq!(detail.2, Some(1.0));
    assert!(detail.3 && !detail.4);
    assert_eq!(detail.6, Some(run_id));
    assert!(detail.5.is_some() && detail.7.is_some());
    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(
        (outcomes.positive_observed, outcomes.missing_censored),
        (1, 0)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn retries_are_exact_attempts_and_settlement_is_not_reused(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-retry").await;
    let bead_id = "bead-retry";
    link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "retry").await.0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "retry-claim",
        database_now(&pool).await,
        Some("retry"),
    )
    .await;
    authoritative_run(&pool, company_id, task_id, "error").await;
    let terminal_run = definitive_success(&pool, company_id, task_id, bead_id, "retry-close").await;
    let attempts: Vec<i32> = sqlx::query_scalar(
        r#"SELECT attempt_number FROM company_flywheel_run_claim_lineage
            WHERE company_id=$1 ORDER BY attempt_number"#,
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(attempts, vec![1, 2]);
    let detail = outcome_detail(&pool, company_id, "retry", database_now(&pool).await).await;
    assert_eq!(detail.0, "mature");
    assert_eq!(detail.2, Some(1.0));
    assert_eq!(detail.6, Some(terminal_run));

    let duplicate = sqlx::query(
        r#"INSERT INTO company_flywheel_outcome_settlements(
               company_id,exploration_decision_id,offer_id,claim_operation_id,task_id,run_id,
               terminal_receipt_id,terminal_sequence,terminal_generation,close_operation_id,
               outcome_code,break_glass,receipt_hash,observed_at)
           SELECT company_id,exploration_decision_id,offer_id,claim_operation_id,task_id,run_id,
                  terminal_receipt_id,terminal_sequence,terminal_generation,close_operation_id,
                  outcome_code,break_glass,receipt_hash,observed_at
             FROM company_flywheel_outcome_settlements WHERE company_id=$1 LIMIT 1"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await;
    let error = duplicate.expect_err("one terminal receipt cannot be attributed twice");
    let database = error
        .as_database_error()
        .expect("database uniqueness error");
    assert_eq!(database.code().as_deref(), Some("23505"));
    assert_eq!(
        database.constraint(),
        Some("uq_flywheel_settlement_terminal_receipt")
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reconciled_claim_retains_provenance_and_score(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-reconciled").await;
    let bead_id = "bead-reconciled";
    link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "reconciled")
            .await
            .0,
        StatusCode::OK
    );
    guided_claim_with_event(
        &pool,
        company_id,
        task_id,
        bead_id,
        "reconciled-claim",
        database_now(&pool).await,
        Some("reconciled"),
        "reconciled_applied",
    )
    .await;
    definitive_success(&pool, company_id, task_id, bead_id, "reconciled-close").await;
    let detail = outcome_detail(&pool, company_id, "reconciled", database_now(&pool).await).await;
    assert_eq!((detail.0.as_str(), detail.2), ("reconciled", Some(1.0)));
    assert!(detail.3 && !detail.4);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn reopened_generation_is_censored_and_never_keeps_old_success(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-reopened").await;
    let bead_id = "bead-reopened";
    link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "reopened")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "reopened-claim",
        database_now(&pool).await,
        Some("reopened"),
    )
    .await;
    definitive_success(&pool, company_id, task_id, bead_id, "reopened-close").await;
    sqlx::query("UPDATE tasks SET state='open' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let detail = outcome_detail(&pool, company_id, "reopened", database_now(&pool).await).await;
    assert_eq!(
        (detail.0.as_str(), detail.1.as_str()),
        ("reopened", "terminal_generation_reopened")
    );
    assert_eq!(detail.2, None);
    assert!(!detail.3 && detail.4);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn preregistered_half_open_claim_window_has_exact_boundary(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-window").await;
    let bead_id = "bead-window";
    link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "window").await.0,
        StatusCode::OK
    );
    let (decision_id, deadline): (Uuid, DateTime<Utc>) = sqlx::query_as(
        r#"SELECT offer.selection_decision_id,offer.claim_not_after
             FROM company_flywheel_exploration_offers offer
             JOIN company_flywheel_selection_decisions decision
               ON decision.company_id=offer.company_id
              AND decision.id=offer.selection_decision_id
            WHERE decision.company_id=$1 AND decision.idempotency_key='window'"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let before = outcome_detail(
        &pool,
        company_id,
        "window",
        deadline - Duration::microseconds(1),
    )
    .await;
    assert_eq!(before.0, "pending");
    let at = outcome_detail(&pool, company_id, "window", deadline).await;
    assert_eq!(
        (at.0.as_str(), at.1.as_str(), at.2),
        ("expired", "claim_window_expired", None)
    );

    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'test','window_claim','task',$2,'{}') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let operation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by,created_at)
           VALUES($1,$2,$3,'claim','window-at-deadline','window-hash','prepared',$4,'test',$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(receipt_id)
    .bind(deadline)
    .fetch_one(&pool)
    .await
    .unwrap();
    let handoff = sqlx::query(
        "INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) VALUES($1,$2,$3)",
    )
    .bind(decision_id)
    .bind(company_id)
    .bind(operation_id)
    .execute(&pool)
    .await;
    assert!(
        handoff.is_ok(),
        "shadow expiry must not reject an authoritative claim handoff"
    );
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind,created_at,effect_at) VALUES($1,0,'applied',$2,$2)",
    )
    .bind(operation_id)
    .bind(deadline)
    .execute(&pool)
    .await
    .unwrap();
    let lineage_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_claim_lineage WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(lineage_count, 0, "expired handoff is censored analytically");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn break_glass_is_ambiguous_until_exact_close_reconciliation(pool: PgPool) {
    const OWNER_TOKEN_HASH: &str =
        "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    let (company_id, task_id, state) = company_task(&pool, "dynamics-break-glass").await;
    let bead_id = "bead-break-glass";
    link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "test",
        "outcome-worker",
    )
    .await
    .unwrap();
    assert_eq!(
        post_selection(state, company_id, task_id, "break-glass")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "break-glass-claim",
        database_now(&pool).await,
        Some("break-glass"),
    )
    .await;
    let run_id = authoritative_run(&pool, company_id, task_id, "settlement_pending").await;
    stamp_completion(&pool, company_id, bead_id, run_id, "outcome-worker")
        .await
        .unwrap();
    sqlx::query(
        "UPDATE tasks SET state='close_pending',terminal_run_id=$3 WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .unwrap();
    let (close, _) = prepare(
        &pool,
        PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: Some(run_id),
            operation: Operation::Close,
            idempotency_key: "break-glass-close",
            actor: "outcome-worker",
        },
    )
    .await
    .unwrap();
    begin_execution(
        &pool,
        company_id,
        close.id,
        "break-glass-close-execution",
        "outcome-test",
        "v1",
    )
    .await
    .unwrap();
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,title,status) VALUES($1,'owner','owner','Owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'test','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(OWNER_TOKEN_HASH)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let governance = serde_json::json!({
        "auth_mode":"principal_token",
        "authenticated_principal":"owner",
        "principal_token_id":token_id,
    });
    let mut tx = pool.begin().await.unwrap();
    let break_glass = break_glass_task_terminal_tx(
        &mut tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Done,
            expected_run_id: Some(run_id),
            actor: "owner",
            reason: "Outcome test preserves uncertainty until external close reconciliation.",
            idempotency_key: "break-glass-outcome",
            principal_token_hash: OWNER_TOKEN_HASH,
            governance: &governance,
        },
    )
    .await
    .unwrap()
    .unwrap();
    assert!(break_glass.created);
    tx.commit().await.unwrap();

    let ambiguous =
        outcome_detail(&pool, company_id, "break-glass", database_now(&pool).await).await;
    assert_eq!(
        (ambiguous.0.as_str(), ambiguous.1.as_str(), ambiguous.2),
        ("ambiguous", "break_glass_not_reconciled", None)
    );
    assert!(!ambiguous.3 && ambiguous.4);

    settle_execution(
        &pool,
        company_id,
        close.id,
        ExecutionObservation {
            classification: "lost_success".into(),
            external_status: Some("closed".into()),
            exit_code: None,
            result_digest: Some("d".repeat(64)),
            gate_evidence_digest: Some("e".repeat(64)),
        },
    )
    .await
    .unwrap();
    let reconciled =
        outcome_detail(&pool, company_id, "break-glass", database_now(&pool).await).await;
    assert_eq!(
        (reconciled.0.as_str(), reconciled.2),
        ("reconciled", Some(1.0))
    );
    assert!(reconciled.3 && !reconciled.4);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn observational_run_cannot_consume_guided_claim_lineage(pool: PgPool) {
    use tracing::instrument::WithSubscriber;

    let (company_id, task_id, state) = company_task(&pool, "dynamics-observational-run").await;
    assert_eq!(
        post_selection(state, company_id, task_id, "observational")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-observational",
        "observational-claim",
        database_now(&pool).await,
        Some("observational"),
    )
    .await;
    let mut tx = pool.begin().await.unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
           VALUES($1,$2,'running','hsm','{"task_lifecycle_authority":"none"}') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let messages = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(messages.reopen().unwrap())
        .finish();
    crate::company_os::flywheel_outcome_lineage::bind_authoritative_run_tx(
        &mut tx, company_id, task_id, run_id,
    )
    .with_subscriber(subscriber)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_run_claim_lineage WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
    let warnings = std::fs::read_to_string(messages.path()).unwrap();
    assert!(
        warnings.contains("guided_run_binding_refused"),
        "{warnings}"
    );
    assert!(warnings.contains(&run_id.to_string()), "{warnings}");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn failed_later_direct_claim_does_not_supersede_definitive_guided_claim(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-failed-direct").await;
    assert_eq!(
        post_selection(state, company_id, task_id, "failed-direct")
            .await
            .0,
        StatusCode::OK
    );
    let base = database_now(&pool).await;
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-guided",
        "guided-applied",
        base,
        Some("failed-direct"),
    )
    .await;
    guided_claim_with_event(
        &pool,
        company_id,
        task_id,
        "bead-direct-refused",
        "direct-refused",
        base + Duration::microseconds(1),
        None,
        "refused",
    )
    .await;
    definitive_success(
        &pool,
        company_id,
        task_id,
        "bead-guided",
        "failed-direct-close",
    )
    .await;
    let detail = outcome_detail(
        &pool,
        company_id,
        "failed-direct",
        database_now(&pool).await,
    )
    .await;
    assert_eq!((detail.0.as_str(), detail.2), ("mature", Some(1.0)));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn immutable_settlement_is_as_of_stable_and_projects_once(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-as-of-stable").await;
    let bead_id = "bead-as-of-stable";
    assert_eq!(
        post_selection(state, company_id, task_id, "as-of-stable")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "as-of-claim",
        database_now(&pool).await,
        Some("as-of-stable"),
    )
    .await;
    let run_id = definitive_success(&pool, company_id, task_id, bead_id, "as-of-close").await;
    let observed_at: DateTime<Utc> = sqlx::query_scalar(
        "SELECT observed_at FROM company_flywheel_outcome_settlements WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let historical = outcome_detail(
        &pool,
        company_id,
        "as-of-stable",
        observed_at - Duration::microseconds(1),
    )
    .await;
    assert_eq!(historical.2, None);
    assert!(!historical.3 && historical.4);

    sqlx::query("UPDATE agent_runs SET status='error' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
    let extra_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,'error',clock_timestamp()) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let extra_receipt: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'test','extra_completion','task',$2,'{}') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO bead_task_correlations(
               company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by)
           VALUES($1,$2,$3,$4,$5,'completed','error','test','test')"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(extra_run)
    .bind(extra_receipt)
    .execute(&pool)
    .await
    .unwrap();
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_outcomes($1,clock_timestamp())",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows, 1,
        "retry and partial evidence cannot fan out one decision"
    );
    let current =
        outcome_detail(&pool, company_id, "as-of-stable", database_now(&pool).await).await;
    assert_eq!((current.0.as_str(), current.2), ("mature", Some(1.0)));
    let historical_again = outcome_detail(
        &pool,
        company_id,
        "as-of-stable",
        observed_at - Duration::microseconds(1),
    )
    .await;
    assert_eq!(historical_again, historical);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_at_preregistered_horizon_remains_censored(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-late-settlement").await;
    let bead_id = "bead-late-settlement";
    assert_eq!(
        post_selection(state, company_id, task_id, "late-settlement")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "late-claim",
        database_now(&pool).await,
        Some("late-settlement"),
    )
    .await;
    definitive_success(&pool, company_id, task_id, bead_id, "late-close").await;
    sqlx::query(
        "ALTER TABLE company_flywheel_outcome_settlements DISABLE TRIGGER company_flywheel_outcome_settlements_append_only",
    )
    .execute(&pool)
    .await
    .unwrap();
    let horizon: DateTime<Utc> = sqlx::query_scalar(
        r#"UPDATE company_flywheel_outcome_settlements settlement
              SET observed_at=offer.outcome_horizon_at
             FROM company_flywheel_exploration_offers offer
            WHERE settlement.company_id=$1 AND offer.company_id=settlement.company_id
              AND offer.id=settlement.offer_id
        RETURNING offer.outcome_horizon_at"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE company_flywheel_outcome_settlements ENABLE TRIGGER company_flywheel_outcome_settlements_append_only",
    )
    .execute(&pool)
    .await
    .unwrap();
    let detail = outcome_detail(
        &pool,
        company_id,
        "late-settlement",
        horizon + Duration::microseconds(1),
    )
    .await;
    assert_eq!(
        (detail.0.as_str(), detail.1.as_str(), detail.2),
        ("censored", "no_definitive_settlement_before_horizon", None)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn run_lineage_rejects_cross_company_substitution(pool: PgPool) {
    let (company_a, task_a, state_a) = company_task(&pool, "dynamics-lineage-tenant-a").await;
    let bead_id = "bead-tenant-a";
    link_bead_to_task(&pool, company_a, bead_id, task_a, "test", "outcome-worker")
        .await
        .unwrap();
    assert_eq!(
        post_selection(state_a, company_a, task_a, "tenant-a")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_a,
        task_a,
        bead_id,
        "tenant-a-claim",
        database_now(&pool).await,
        Some("tenant-a"),
    )
    .await;
    authoritative_run(&pool, company_a, task_a, "running").await;

    let (company_b, task_b, _) = company_task(&pool, "dynamics-lineage-tenant-b").await;
    let foreign_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_b)
    .bind(task_b)
    .fetch_one(&pool)
    .await
    .unwrap();
    let substitution = sqlx::query(
        r#"INSERT INTO company_flywheel_run_claim_lineage(
               company_id,exploration_decision_id,offer_id,claim_operation_id,
               task_id,run_id,attempt_number,claim_ledger_sequence)
           SELECT company_id,exploration_decision_id,offer_id,claim_operation_id,
                  task_id,$2,2,claim_ledger_sequence
             FROM company_flywheel_exploration_claim_lineage
            WHERE company_id=$1 LIMIT 1"#,
    )
    .bind(company_a)
    .bind(foreign_run)
    .execute(&pool)
    .await;
    assert!(
        substitution.is_err(),
        "run lineage must preserve composite tenant identity"
    );
}
