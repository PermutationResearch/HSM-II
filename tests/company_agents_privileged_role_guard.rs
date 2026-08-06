//! `company_agents` privileged-role guard (bead `hsm-7pr8`, slice 4).
//!
//! Of eleven columns on `company_agents` only `role` carries authority: an
//! owner/admin agent can grant delegations, change work-package policy, and
//! approve its own work. So the control is on privileged role *values*, not on
//! the table — and it has to be a trigger, because a column grant says which
//! columns may be written, never which values.
//!
//! These run as the runtime role explicitly, because that is the only way to
//! see the guard at all: the default test pool connects as the schema owner,
//! which the guard exempts (that exemption is what lets SECURITY DEFINER
//! routines through).

use sqlx::{Connection, PgPool};
use uuid::Uuid;

const INSUFFICIENT_PRIVILEGE: &str = "42501";

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
    )
    .bind(slug)
    .fetch_one(pool)
    .await
    .expect("seed company")
}

/// A connection that has assumed the runtime role, i.e. what the server
/// actually runs as.
async fn as_runtime(pool: &PgPool) -> sqlx::pool::PoolConnection<sqlx::Postgres> {
    let mut conn = pool.acquire().await.expect("acquire");
    sqlx::query("SET ROLE hsm_company_runtime")
        .execute(&mut *conn)
        .await
        .expect("assume the runtime role");
    conn
}

fn assert_refused(error: sqlx::Error, context: &str) {
    let code = error
        .as_database_error()
        .and_then(|db| db.code())
        .map(|c| c.into_owned());
    assert_eq!(
        code.as_deref(),
        Some(INSUFFICIENT_PRIVILEGE),
        "{context}: expected insufficient_privilege, got {error}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_runtime_cannot_mint_a_privileged_agent(pool: PgPool) {
    let company_id = seed_company(&pool, "agents-guard-mint").await;
    let mut conn = as_runtime(&pool).await;

    for role in ["owner", "admin", "OWNER"] {
        let err = sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,$3,'active')",
        )
        .bind(company_id)
        .bind(format!("forged-{role}"))
        .bind(role)
        .execute(&mut *conn)
        .await
        .expect_err("minting a privileged agent must be refused");
        assert_refused(err, &format!("INSERT role={role}"));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_runtime_cannot_promote_an_agent(pool: PgPool) {
    // The escalation that matters: an ordinary agent the runtime legitimately
    // created, raised to owner afterwards.
    let company_id = seed_company(&pool, "agents-guard-promote").await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker-a','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed worker");

    let mut conn = as_runtime(&pool).await;
    let err = sqlx::query("UPDATE company_agents SET role='owner' WHERE id=$1")
        .bind(agent_id)
        .execute(&mut *conn)
        .await
        .expect_err("self-promotion must be refused");
    assert_refused(err, "UPDATE role");

    let role: String = sqlx::query_scalar("SELECT role FROM company_agents WHERE id=$1")
        .bind(agent_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(role, "worker", "the refused update must not have landed");
}

#[sqlx::test(migrations = "./migrations")]
async fn ordinary_agent_management_is_untouched(pool: PgPool) {
    // The guard targets authority, not the table. Everything the runtime
    // legitimately does with agents must still work, or this slice would have
    // broken agent creation outright.
    let company_id = seed_company(&pool, "agents-guard-ordinary").await;
    let mut conn = as_runtime(&pool).await;

    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker-b','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&mut *conn)
    .await
    .expect("the runtime may still create ordinary agents");

    sqlx::query("UPDATE company_agents SET briefing='brief', budget_monthly_cents=100 WHERE id=$1")
        .bind(agent_id)
        .execute(&mut *conn)
        .await
        .expect("ordinary columns remain writable");

    // Editing an existing agent without touching `role` must not trip the
    // guard even when that agent IS privileged.
    let owner_id: Uuid = sqlx::query_scalar("SELECT company_agent_seed_owner($1,'owner')")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed owner through the definer");
    sqlx::query("UPDATE company_agents SET briefing='owner brief' WHERE id=$1")
        .bind(owner_id)
        .execute(&mut *conn)
        .await
        .expect("editing a privileged agent's ordinary columns is allowed");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_runtime_can_still_take_a_locking_read(pool: PgPool) {
    // The regression this slice was designed around. `FOR SHARE` needs UPDATE
    // privilege, so a table-wide revoke here would have broken eight sites the
    // way slice 2 broke the token lane. This slice uses a trigger instead, and
    // this test is what would catch a future slice reaching for the revoke.
    let company_id = seed_company(&pool, "agents-guard-locking").await;
    sqlx::query("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker-c','worker','active')")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed");

    let mut conn = as_runtime(&pool).await;
    let locked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT 1 FROM company_agents WHERE company_id=$1 LIMIT 1 FOR SHARE) s",
    )
    .bind(company_id)
    .fetch_one(&mut *conn)
    .await
    .expect("the runtime must still be able to lock agent rows");
    assert_eq!(locked, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn promotion_through_the_routine_requires_an_owner_actor(pool: PgPool) {
    let company_id = seed_company(&pool, "agents-guard-routine").await;
    let owner_id: Uuid = sqlx::query_scalar("SELECT company_agent_seed_owner($1,'owner')")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed owner");
    let worker_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'worker-d','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed worker");

    // A non-privileged actor cannot promote, even through the routine — the
    // routine re-checks standing rather than trusting its caller.
    let err = sqlx::query("SELECT company_agent_role_set($1,$2,$3,'admin')")
        .bind(company_id)
        .bind(worker_id)
        .bind(worker_id)
        .execute(&pool)
        .await
        .expect_err("a worker must not be able to promote anyone");
    assert_refused(err, "role_set by a worker");

    // The owner can.
    let promoted: String = sqlx::query_scalar("SELECT company_agent_role_set($1,$2,$3,'admin')")
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .fetch_one(&pool)
        .await
        .expect("an owner may promote");
    assert_eq!(promoted, "admin");
}

#[sqlx::test(migrations = "./migrations")]
async fn owner_seeding_is_one_shot(pool: PgPool) {
    // A replayed or forged bootstrap must not mint a second owner.
    let company_id = seed_company(&pool, "agents-guard-seed").await;
    sqlx::query_scalar::<_, Uuid>("SELECT company_agent_seed_owner($1,'owner')")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("first seed");

    let err = sqlx::query("SELECT company_agent_seed_owner($1,'second-owner')")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect_err("a second owner must be refused");
    assert_eq!(
        err.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("23505"),
        "expected unique_violation, got {err}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn the_guard_binds_the_definer_routines_too(pool: PgPool) {
    // `company_agent_role_set` handles privileged roles only; ordinary role
    // changes stay on the plain UPDATE path and must not be laundered through
    // the routine to bypass anything.
    let company_id = seed_company(&pool, "agents-guard-scope").await;
    let owner_id: Uuid = sqlx::query_scalar("SELECT company_agent_seed_owner($1,'owner')")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed owner");

    let err = sqlx::query("SELECT company_agent_role_set($1,$2,$2,'worker')")
        .bind(company_id)
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect_err("the routine must refuse non-privileged roles");
    assert_eq!(
        err.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("23514"),
        "expected check_violation, got {err}"
    );
}

/// Keeps the connection import used even if the helper shape changes.
#[allow(dead_code)]
fn _assert_conn_trait_in_scope<C: Connection>() {}
