//! Production-role, failure-isolation, and receipt-integrity regressions.

use super::*;
use sqlx::postgres::PgPoolOptions;

use super::outcome_lineage::{
    applied_claim, company_task, database_now, definitive_success, outcome_detail,
};

async fn runtime_role_pool(pool: &PgPool) -> PgPool {
    PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .expect("connect production runtime-role pool")
}

async fn reject_analytics_inserts(pool: &PgPool, table: &str, trigger: &str) {
    sqlx::query(
        r#"CREATE OR REPLACE FUNCTION company_flywheel_test_reject_insert()
           RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN RAISE EXCEPTION 'injected analytical storage failure'; END $$"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(&format!(
        "CREATE TRIGGER {trigger} BEFORE INSERT ON {table} \
         FOR EACH ROW EXECUTE FUNCTION company_flywheel_test_reject_insert()"
    ))
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn production_runtime_role_binds_and_reads_tenant_lineage(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-runtime-role").await;
    assert_eq!(
        post_selection(state, company_id, task_id, "runtime-role")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-runtime-role",
        "runtime-role-claim",
        database_now(&pool).await,
        Some("runtime-role"),
    )
    .await;

    let role_pool = runtime_role_pool(&pool).await;
    let mut tx = company_os_core::database::begin_tenant_transaction(&role_pool, company_id)
        .await
        .expect("runtime tenant transaction");
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) \
         VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .expect("runtime role inserts canonical run");
    crate::company_os::flywheel_outcome_lineage::bind_authoritative_run_tx(
        &mut tx, company_id, task_id, run_id,
    )
    .await
    .expect("runtime role binds exact claim lineage");
    tx.commit().await.unwrap();

    let outcomes = super::super::super::load_outcomes(&role_pool, company_id, 7)
        .await
        .expect("runtime role reads tenant outcome projection");
    assert_eq!(outcomes.pending_censored, 1);
    let bound: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_run_claim_lineage \
         WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(bound, 1, "production role must not silently lose lineage");
    role_pool.close().await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn failed_offer_capture_remains_an_explicit_censored_decision(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-offer-capture-fault").await;
    reject_analytics_inserts(
        &pool,
        "company_flywheel_exploration_offers",
        "reject_outcome_offer_insert",
    )
    .await;
    assert_eq!(
        post_selection(state, company_id, task_id, "offer-capture-fault")
            .await
            .0,
        StatusCode::OK,
        "advisory offer failure cannot block the sealed decision"
    );
    let (decisions, offers): (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_flywheel_exploration_decisions WHERE company_id=$1),
             (SELECT count(*) FROM company_flywheel_exploration_offers WHERE company_id=$1)"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((decisions, offers), (1, 0));
    let detail = outcome_detail(
        &pool,
        company_id,
        "offer-capture-fault",
        database_now(&pool).await,
    )
    .await;
    assert_eq!(
        (detail.0.as_str(), detail.1.as_str(), detail.2, detail.3),
        (
            "offer_capture_missing",
            "offer_capture_missing",
            None,
            false
        )
    );
    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(
        (outcomes.ambiguous_censored, outcomes.missing_censored),
        (1, 1)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn legacy_untrusted_effect_time_cannot_backfill_claim_lineage(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-legacy-effect").await;
    assert_eq!(
        post_selection(state, company_id, task_id, "legacy-effect")
            .await
            .0,
        StatusCode::OK
    );
    let (decision_id, receipt_id, deadline): (Uuid, Uuid, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as(
            r#"SELECT decision.id,decision.receipt_id,offer.claim_not_after
                 FROM company_flywheel_selection_decisions decision
                 JOIN company_flywheel_exploration_offers offer
                   ON offer.company_id=decision.company_id
                  AND offer.selection_decision_id=decision.id
                WHERE decision.company_id=$1 AND decision.idempotency_key='legacy-effect'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let operation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by,updated_at)
           VALUES($1,'bead-legacy-effect',$2,'claim','legacy-effect-claim',
                  'legacy-effect-hash','prepared',$3,'test',$4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(receipt_id)
    .bind(deadline - chrono::Duration::milliseconds(1))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_bead_outbox_events(
               operation_id,sequence,kind,created_at,effect_at,effect_time_trusted)
           VALUES($1,0,'applied',$2,$2,false)"#,
    )
    .bind(operation_id)
    .bind(deadline - chrono::Duration::milliseconds(1))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) \
         VALUES($1,$2,$3)",
    )
    .bind(decision_id)
    .bind(company_id)
    .bind(operation_id)
    .execute(&pool)
    .await
    .unwrap();
    let lineage: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_claim_lineage \
         WHERE company_id=$1 AND claim_operation_id=$2",
    )
    .bind(company_id)
    .bind(operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        lineage, 0,
        "untrusted legacy clock cannot create exact lineage"
    );
    let detail = outcome_detail(
        &pool,
        company_id,
        "legacy-effect",
        deadline + chrono::Duration::microseconds(1),
    )
    .await;
    assert_eq!(
        (detail.0.as_str(), detail.2, detail.3),
        ("expired", None, false)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn broken_analytics_storage_never_blocks_claim_terminal_or_reopen_authority(pool: PgPool) {
    let (claim_company, claim_task, claim_state) =
        company_task(&pool, "dynamics-fault-claim").await;
    assert_eq!(
        post_selection(claim_state, claim_company, claim_task, "fault-claim")
            .await
            .0,
        StatusCode::OK
    );
    reject_analytics_inserts(
        &pool,
        "company_flywheel_exploration_claim_lineage",
        "reject_claim_lineage_insert",
    )
    .await;
    applied_claim(
        &pool,
        claim_company,
        claim_task,
        "bead-fault-claim",
        "fault-claim-operation",
        database_now(&pool).await,
        Some("fault-claim"),
    )
    .await;
    let definitive_events: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_bead_outbox_events event
             JOIN company_bead_outbox_operations operation ON operation.id=event.operation_id
            WHERE operation.company_id=$1 AND operation.task_id=$2
              AND event.kind='applied'"#,
    )
    .bind(claim_company)
    .bind(claim_task)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(definitive_events, 1, "claim authority must still commit");
    sqlx::query(
        "DROP TRIGGER reject_claim_lineage_insert \
         ON company_flywheel_exploration_claim_lineage",
    )
    .execute(&pool)
    .await
    .unwrap();

    let (terminal_company, terminal_task, terminal_state) =
        company_task(&pool, "dynamics-fault-terminal").await;
    let terminal_bead = "bead-fault-terminal";
    assert_eq!(
        post_selection(
            terminal_state,
            terminal_company,
            terminal_task,
            "fault-terminal",
        )
        .await
        .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        terminal_company,
        terminal_task,
        terminal_bead,
        "fault-terminal-claim",
        database_now(&pool).await,
        Some("fault-terminal"),
    )
    .await;
    reject_analytics_inserts(
        &pool,
        "company_flywheel_outcome_settlements",
        "reject_outcome_settlement_insert",
    )
    .await;
    definitive_success(
        &pool,
        terminal_company,
        terminal_task,
        terminal_bead,
        "fault-terminal-close",
    )
    .await;
    let terminal_state: String =
        sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(terminal_company)
            .bind(terminal_task)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        terminal_state, "done",
        "terminal authority must still commit"
    );
    sqlx::query(
        "DROP TRIGGER reject_outcome_settlement_insert \
         ON company_flywheel_outcome_settlements",
    )
    .execute(&pool)
    .await
    .unwrap();

    let (reopen_company, reopen_task, reopen_state) =
        company_task(&pool, "dynamics-fault-reopen").await;
    let reopen_bead = "bead-fault-reopen";
    assert_eq!(
        post_selection(reopen_state, reopen_company, reopen_task, "fault-reopen")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        reopen_company,
        reopen_task,
        reopen_bead,
        "fault-reopen-claim",
        database_now(&pool).await,
        Some("fault-reopen"),
    )
    .await;
    definitive_success(
        &pool,
        reopen_company,
        reopen_task,
        reopen_bead,
        "fault-reopen-close",
    )
    .await;
    reject_analytics_inserts(
        &pool,
        "company_flywheel_task_reopens",
        "reject_task_reopen_insert",
    )
    .await;
    sqlx::query("UPDATE tasks SET state='open' WHERE company_id=$1 AND id=$2")
        .bind(reopen_company)
        .bind(reopen_task)
        .execute(&pool)
        .await
        .expect("reopen survives broken analytical storage");
    let reopened: String =
        sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(reopen_company)
            .bind(reopen_task)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(reopened, "open");
    let lost_capture = outcome_detail(
        &pool,
        reopen_company,
        "fault-reopen",
        database_now(&pool).await,
    )
    .await;
    assert_eq!(
        (lost_capture.0.as_str(), lost_capture.2, lost_capture.3),
        ("reopened", None, false),
        "authoritative task state must fail closed when reopen analytics are missing"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_receipt_mismatch_or_broken_prefix_is_never_scorable(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-receipt-integrity").await;
    let bead_id = "bead-receipt-integrity";
    assert_eq!(
        post_selection(state, company_id, task_id, "receipt-integrity")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "receipt-integrity-claim",
        database_now(&pool).await,
        Some("receipt-integrity"),
    )
    .await;
    definitive_success(
        &pool,
        company_id,
        task_id,
        bead_id,
        "receipt-integrity-close",
    )
    .await;

    sqlx::query(
        "ALTER TABLE company_flywheel_outcome_settlements DISABLE TRIGGER \
         company_flywheel_outcome_settlements_append_only",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE company_flywheel_outcome_settlements SET receipt_hash=$2 WHERE company_id=$1",
    )
    .bind(company_id)
    .bind("f".repeat(64))
    .execute(&pool)
    .await
    .unwrap();
    let mismatch = outcome_detail(
        &pool,
        company_id,
        "receipt-integrity",
        database_now(&pool).await,
    )
    .await;
    assert_eq!((mismatch.0.as_str(), mismatch.2), ("ambiguous", None));

    sqlx::query(
        r#"UPDATE company_flywheel_outcome_settlements settlement
              SET receipt_hash=receipt.receipt_hash
             FROM company_terminal_receipts receipt
            WHERE settlement.company_id=$1 AND receipt.company_id=settlement.company_id
              AND receipt.id=settlement.terminal_receipt_id"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE company_terminal_receipts DISABLE TRIGGER company_terminal_receipts_append_only",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE company_terminal_receipts SET previous_hash=$2 WHERE company_id=$1")
        .bind(company_id)
        .bind("1".repeat(64))
        .execute(&pool)
        .await
        .unwrap();
    let broken_prefix = outcome_detail(
        &pool,
        company_id,
        "receipt-integrity",
        database_now(&pool).await,
    )
    .await;
    assert_eq!(
        (broken_prefix.0.as_str(), broken_prefix.2),
        ("ambiguous", None)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn later_receipt_append_cannot_change_historical_scoreability(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-receipt-prefix").await;
    let bead_id = "bead-receipt-prefix";
    assert_eq!(
        post_selection(state, company_id, task_id, "receipt-prefix")
            .await
            .0,
        StatusCode::OK
    );
    applied_claim(
        &pool,
        company_id,
        task_id,
        bead_id,
        "receipt-prefix-claim",
        database_now(&pool).await,
        Some("receipt-prefix"),
    )
    .await;
    definitive_success(&pool, company_id, task_id, bead_id, "receipt-prefix-close").await;
    let as_of = database_now(&pool).await;
    let before = outcome_detail(&pool, company_id, "receipt-prefix", as_of).await;
    assert_eq!((before.0.as_str(), before.2), ("mature", Some(1.0)));

    let later_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'Later receipt','open',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (sequence, previous_hash): (i64, String) = sqlx::query_as(
        "SELECT last_sequence+1,last_receipt_hash FROM company_terminal_receipt_heads \
         WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let receipt_id = Uuid::new_v4();
    let payload = json!({"schema":"company_os.terminal_receipt.v2","from_state":"open"});
    let receipt_hash: String = sqlx::query_scalar(
        "SELECT company_terminal_receipt_hash($1,$2,$3,$4,NULL,0,'done', \
         'terminal_settled',$5,$6)",
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(sequence)
    .bind(later_task)
    .bind(&previous_hash)
    .bind(sqlx::types::Json(payload.clone()))
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_terminal_receipts(
               id,company_id,sequence,task_id,terminal_generation,terminal_state,
               receipt_kind,previous_hash,receipt_hash,payload)
           VALUES($1,$2,$3,$4,0,'done','terminal_settled',$5,$6,$7)"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(sequence)
    .bind(later_task)
    .bind(previous_hash)
    .bind(receipt_hash)
    .bind(sqlx::types::Json(payload))
    .execute(&pool)
    .await
    .unwrap();

    let historical = outcome_detail(&pool, company_id, "receipt-prefix", as_of).await;
    let current = outcome_detail(
        &pool,
        company_id,
        "receipt-prefix",
        database_now(&pool).await,
    )
    .await;
    assert_eq!(historical, before);
    assert_eq!((current.0.as_str(), current.2), ("mature", Some(1.0)));
}
