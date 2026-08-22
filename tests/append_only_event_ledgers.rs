//! Append-only enforcement for event ledgers the runtime could silently
//! rewrite (bead `hsm-hhpx`, epic `hsm-collab-layer-trustworthy-core-eoqe`).
//!
//! Migration `20260805120000__append_only_event_ledgers.sql` closes an
//! audit-integrity gap: seven `%_events` tables held runtime `UPDATE`/`DELETE`
//! with no append-only trigger. The highest-stakes one is
//! `hitl_override_events` — a record of "a human approved this" that the
//! runtime could edit afterwards, with no receipt of the rewrite.
//!
//! These tests assert behaviour, not just catalog shape, because a trigger
//! that exists but does not fire is the failure mode worth catching. The
//! catalog test exists only to prove the migration wired *every* ledger in the
//! set, which behaviour alone would not show if a table were quietly dropped
//! from the loop.
//!
//! `dead_star_royalty_events` is deliberately different: it carries mutable
//! settlement state behind an event-shaped name, so its guard permits exactly
//! the one-shot `pending -> settled` transition and nothing else.

use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Every append-only refusal in this schema raises `check_violation`, matching
/// `20260730070000__immutable_task_event_ledger.sql`.
const CHECK_VIOLATION: &str = "23514";

/// The ledgers with no legitimate rewriter, in the order the migration wires
/// them. Kept in sync with the `ledgers` array in the migration.
const PURE_APPEND_ONLY_LEDGERS: [&str; 6] = [
    "hitl_override_events",
    "run_execution_events",
    "company_os_agent_file_lease_events",
    "company_reputation_events",
    "company_scenario_events",
    "company_template_adoption_events",
];

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
    )
    .bind(slug)
    .bind(slug)
    .fetch_one(pool)
    .await
    .expect("seed company")
}

fn assert_refused(error: sqlx::Error, context: &str) {
    let code = error
        .as_database_error()
        .and_then(|db| db.code())
        .map(|code| code.into_owned());
    assert_eq!(
        code.as_deref(),
        Some(CHECK_VIOLATION),
        "{context}: expected check_violation, got {error}"
    );
}

/// Runs the two mutations every pure append-only ledger must refuse.
async fn assert_append_only(pool: &PgPool, table: &str, set_clause: &str, predicate: &str) {
    let update = sqlx::query(&format!(
        "UPDATE {table} SET {set_clause} WHERE {predicate}"
    ))
    .execute(pool)
    .await
    .expect_err(&format!("{table} must refuse UPDATE"));
    assert_refused(update, &format!("{table} UPDATE"));

    let delete = sqlx::query(&format!("DELETE FROM {table} WHERE {predicate}"))
        .execute(pool)
        .await
        .expect_err(&format!("{table} must refuse DELETE"));
    assert_refused(delete, &format!("{table} DELETE"));
}

// ── The ledger that matters most ─────────────────────────────────────────────

#[sqlx::test(migrations = "./migrations")]
async fn hitl_override_records_cannot_be_rewritten_or_erased(pool: PgPool) {
    let company_id = seed_company(&pool, "hitl-append-only").await;
    let event_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO hitl_override_events
             (company_id,user_ref,action_kind,os_decision,human_override,direction)
         VALUES($1,'operator@example.test','deploy','deny','allow','override')
         RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("record a human override");

    // The scenario this guards: an operator later audits *why* an automated
    // action was permitted. If the runtime can flip the override after the
    // fact, that audit reads a fabricated approval.
    assert_append_only(
        &pool,
        "hitl_override_events",
        "human_override='deny', os_decision='allow'",
        &format!("id='{event_id}'"),
    )
    .await;

    let row =
        sqlx::query("SELECT human_override, os_decision FROM hitl_override_events WHERE id=$1")
            .bind(event_id)
            .fetch_one(&pool)
            .await
            .expect("the override survives both refused mutations");
    assert_eq!(row.get::<String, _>("human_override"), "allow");
    assert_eq!(row.get::<String, _>("os_decision"), "deny");
}

// ── The remaining pure ledgers ───────────────────────────────────────────────

#[sqlx::test(migrations = "./migrations")]
async fn run_execution_events_cannot_be_rewritten_or_erased(pool: PgPool) {
    let company_id = seed_company(&pool, "run-events-append-only").await;
    let run_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO agent_runs(company_id,status) VALUES($1,'running') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed run");

    // The insert trigger requires the event sequence to match the parent's
    // reserved value, so read it rather than assuming zero.
    let next_seq =
        sqlx::query_scalar::<_, i64>("SELECT next_event_seq FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("read the reserved sequence");

    sqlx::query(
        "INSERT INTO run_execution_events(run_id,company_id,event_seq,event_type)
         VALUES($1,$2,$3,'step')",
    )
    .bind(run_id)
    .bind(company_id)
    .bind(next_seq)
    .execute(&pool)
    .await
    .expect("append a run execution event");

    assert_append_only(
        &pool,
        "run_execution_events",
        "event_type='forged'",
        &format!("run_id='{run_id}'"),
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn agent_file_lease_events_cannot_be_rewritten_or_erased(pool: PgPool) {
    let company_id = seed_company(&pool, "lease-events-append-only").await;
    sqlx::query(
        "INSERT INTO company_os_agent_file_lease_events
             (company_id,lease_id,path,agent_id,event)
         VALUES($1,$2,'src/main.rs','agent-a','acquired')",
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect("append a lease event");

    assert_append_only(
        &pool,
        "company_os_agent_file_lease_events",
        "event='released'",
        &format!("company_id='{company_id}'"),
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn reputation_events_cannot_be_rewritten_or_erased(pool: PgPool) {
    let company_id = seed_company(&pool, "reputation-append-only").await;
    sqlx::query(
        "INSERT INTO company_reputation_events
             (company_id,subject_type,subject_ref,event_kind,score)
         VALUES($1,'agent','agent-a','approval',0.25)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("append a reputation event");

    assert_append_only(
        &pool,
        "company_reputation_events",
        "score=1.0",
        &format!("company_id='{company_id}'"),
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn scenario_events_cannot_be_rewritten_or_erased(pool: PgPool) {
    let company_id = seed_company(&pool, "scenario-append-only").await;
    let scenario_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO company_scenarios(company_id,title,prompt)
         VALUES($1,'append only','prompt') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed scenario");

    sqlx::query(
        "INSERT INTO company_scenario_events(company_id,scenario_id,seq,event_type)
         VALUES($1,$2,1,'started')",
    )
    .bind(company_id)
    .bind(scenario_id)
    .execute(&pool)
    .await
    .expect("append a scenario event");

    assert_append_only(
        &pool,
        "company_scenario_events",
        "event_type='forged'",
        &format!("scenario_id='{scenario_id}'"),
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn template_adoption_events_cannot_be_rewritten_or_erased(pool: PgPool) {
    let company_id = seed_company(&pool, "template-adoption-append-only").await;
    sqlx::query(
        "INSERT INTO company_template_adoption_events(company_id,template_key,event_kind)
         VALUES($1,'onboarding','adopted')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("append a template adoption event");

    assert_append_only(
        &pool,
        "company_template_adoption_events",
        "event_kind='withdrawn'",
        &format!("company_id='{company_id}'"),
    )
    .await;
}

// ── The royalty ledger, which has a legitimate rewrite ───────────────────────

async fn seed_pending_royalty(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id = seed_company(pool, slug).await;
    let contributor_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO dead_star_contributors(company_id,contributor_name)
         VALUES($1,'contributor') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed contributor");

    let event_id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO dead_star_royalty_events
             (company_id,contributor_id,event_kind,amount_usd,settlement_status)
         VALUES($1,$2,'review',10.00,'pending') RETURNING id",
    )
    .bind(company_id)
    .bind(contributor_id)
    .fetch_one(pool)
    .await
    .expect("seed a pending royalty");

    (event_id, contributor_id)
}

#[sqlx::test(migrations = "./migrations")]
async fn royalty_settlement_is_permitted_once(pool: PgPool) {
    let (event_id, _) = seed_pending_royalty(&pool, "royalty-settles-once").await;

    // The lane `dead_star.rs` actually runs must still work.
    let settled = sqlx::query_scalar::<_, Uuid>(
        "UPDATE dead_star_royalty_events
            SET settlement_status='settled', settled_at=now()
          WHERE id=$1 AND settlement_status='pending' RETURNING id",
    )
    .bind(event_id)
    .fetch_optional(&pool)
    .await
    .expect("settlement is a legitimate rewrite");
    assert_eq!(settled, Some(event_id), "the pending -> settled move works");

    // But it is one-shot: a second settlement cannot restate the outcome.
    let resettle = sqlx::query(
        "UPDATE dead_star_royalty_events SET settlement_status='settled', settled_at=now() WHERE id=$1",
    )
    .bind(event_id)
    .execute(&pool)
    .await
    .expect_err("re-settlement must be refused");
    assert_refused(resettle, "royalty re-settlement");

    // And it is one-way: settled cannot be walked back to pending.
    let reopen =
        sqlx::query("UPDATE dead_star_royalty_events SET settlement_status='pending' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("reopening a settled royalty must be refused");
    assert_refused(reopen, "royalty reopen");
}

#[sqlx::test(migrations = "./migrations")]
async fn royalty_cancellation_is_permitted_and_is_also_terminal(pool: PgPool) {
    // `settlement_status`'s own CHECK admits 'cancelled', so the guard must not
    // refuse it even though no Rust writer sets it today — otherwise wiring
    // that lane later surfaces as an opaque trigger error.
    let (event_id, _) = seed_pending_royalty(&pool, "royalty-cancels").await;

    sqlx::query("UPDATE dead_star_royalty_events SET settlement_status='cancelled' WHERE id=$1")
        .bind(event_id)
        .execute(&pool)
        .await
        .expect("cancelling a pending royalty is legitimate");

    // Terminal means terminal: a cancelled royalty cannot be settled after all.
    let revive = sqlx::query(
        "UPDATE dead_star_royalty_events SET settlement_status='settled', settled_at=now() WHERE id=$1",
    )
    .bind(event_id)
    .execute(&pool)
    .await
    .expect_err("a cancelled royalty must not be settled afterwards");
    assert_refused(revive, "royalty revive");
}

#[sqlx::test(migrations = "./migrations")]
async fn royalty_cannot_move_pending_to_a_non_terminal_state(pool: PgPool) {
    let (event_id, _) = seed_pending_royalty(&pool, "royalty-non-terminal").await;

    // 'pending' -> 'pending' is not a transition; it is a no-op rewrite that
    // would let settlement_meta be edited indefinitely.
    let stall = sqlx::query(
        "UPDATE dead_star_royalty_events SET settlement_meta='{\"note\":\"edited\"}'::jsonb WHERE id=$1",
    )
    .bind(event_id)
    .execute(&pool)
    .await
    .expect_err("a pending royalty must not be edited in place");
    assert_refused(stall, "royalty in-place edit");
}

#[sqlx::test(migrations = "./migrations")]
async fn royalty_identity_and_amount_stay_immutable(pool: PgPool) {
    let (event_id, _) = seed_pending_royalty(&pool, "royalty-immutable-identity").await;

    // Payout attribution that can be edited after the fact is not evidence,
    // so the amount is immutable even on the otherwise-permitted transition.
    let amount = sqlx::query(
        "UPDATE dead_star_royalty_events
            SET settlement_status='settled', amount_usd=999.00 WHERE id=$1",
    )
    .bind(event_id)
    .execute(&pool)
    .await
    .expect_err("amount must not ride along with settlement");
    assert_refused(amount, "royalty amount rewrite");

    let (other_id, other_contributor) =
        seed_pending_royalty(&pool, "royalty-immutable-identity-other").await;
    let _ = other_id;
    let contributor = sqlx::query(
        "UPDATE dead_star_royalty_events
            SET settlement_status='settled', contributor_id=$2 WHERE id=$1",
    )
    .bind(event_id)
    .bind(other_contributor)
    .execute(&pool)
    .await
    .expect_err("attribution must not be reassigned");
    assert_refused(contributor, "royalty contributor rewrite");

    let deleted = sqlx::query("DELETE FROM dead_star_royalty_events WHERE id=$1")
        .bind(event_id)
        .execute(&pool)
        .await
        .expect_err("royalty rows must not be deletable");
    assert_refused(deleted, "royalty delete");

    // The row is untouched by all three refusals.
    // Compared in SQL rather than as text: amount_usd is NUMERIC(_, 6), so a
    // string compare would pin the column's scale instead of its value.
    let row = sqlx::query(
        "SELECT settlement_status, amount_usd = 10.00 AS amount_intact
           FROM dead_star_royalty_events WHERE id=$1",
    )
    .bind(event_id)
    .fetch_one(&pool)
    .await
    .expect("the royalty survives");
    assert_eq!(row.get::<String, _>("settlement_status"), "pending");
    assert!(
        row.get::<bool, _>("amount_intact"),
        "the amount was rewritten"
    );
}

// ── Coverage of the set itself ───────────────────────────────────────────────

#[sqlx::test(migrations = "./migrations")]
async fn every_ledger_in_the_set_carries_its_trigger(pool: PgPool) {
    // Behaviour tests above prove each guard fires. This proves none was
    // quietly dropped from the migration's loop.
    for table in PURE_APPEND_ONLY_LEDGERS {
        let present = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid=t.tgrelid
             WHERE NOT t.tgisinternal AND c.relname=$1 AND t.tgname=$2",
        )
        .bind(table)
        .bind(format!("{table}_append_only_trg"))
        .fetch_one(&pool)
        .await
        .expect("read the catalog");
        assert_eq!(present, 1, "{table} is missing its append-only trigger");
    }

    let royalty = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid=t.tgrelid
         WHERE NOT t.tgisinternal AND c.relname='dead_star_royalty_events'
           AND t.tgname='dead_star_royalty_events_settlement_only_trg'",
    )
    .fetch_one(&pool)
    .await
    .expect("read the catalog");
    assert_eq!(royalty, 1, "the royalty settlement guard is missing");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_runtime_role_no_longer_holds_rewrite_grants(pool: PgPool) {
    // Defense in depth behind the triggers: the trigger binds every role, the
    // grant binds only this one. Matches how governance_events_stored is set up.
    for table in PURE_APPEND_ONLY_LEDGERS {
        let grants = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM information_schema.role_table_grants
             WHERE table_name=$1 AND grantee='hsm_company_runtime'
               AND privilege_type IN ('UPDATE','DELETE')",
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .expect("read grants");
        assert_eq!(grants, 0, "{table} still grants the runtime a rewrite");
    }

    // The royalty lane keeps UPDATE for the settlement the trigger constrains.
    let royalty_delete = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM information_schema.role_table_grants
         WHERE table_name='dead_star_royalty_events' AND grantee='hsm_company_runtime'
           AND privilege_type='DELETE'",
    )
    .fetch_one(&pool)
    .await
    .expect("read grants");
    assert_eq!(royalty_delete, 0, "the runtime should not delete royalties");

    let royalty_update = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM information_schema.role_table_grants
         WHERE table_name='dead_star_royalty_events' AND grantee='hsm_company_runtime'
           AND privilege_type='UPDATE'",
    )
    .fetch_one(&pool)
    .await
    .expect("read grants");
    assert_eq!(
        royalty_update, 1,
        "settlement still needs UPDATE; the trigger is what constrains it"
    );
}
