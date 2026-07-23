//! VCS broker startup-recovery attestation (bead
//! `hsm-vcs-broker-hardening-followups-mdo`, item 1).
//!
//! Migration `20260723010000` requires that the recovery state-transition
//! functions run inside a genuine startup-recovery session — the session that
//! holds the broker recovery advisory lock — instead of being callable ad hoc
//! by any holder of the broker role. These tests prove the session assertion
//! runs BEFORE any row mutation: a broker-role call without the lock is
//! refused, and holding the exact lock lets the call reach its row logic.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

// Keep in sync with VCS_BROKER_RECOVERY_LOCK_NAMESPACE / _ID in
// src/company_os/vcs_broker.rs (0x48534d56, 0x4252_4f4b).
const RECOVERY_LOCK_NAMESPACE: i32 = 0x4853_4d56;
const RECOVERY_LOCK_ID: i32 = 0x4252_4f4b;

async fn become_broker(conn: &mut PgConnection) {
    sqlx::query("SET ROLE hsm_vcs_broker")
        .execute(&mut *conn)
        .await
        .expect("assume the broker role");
}

async fn call_record_published(conn: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_vcs_broker_recovery_record_published($1,$2,$3,$4,$5)")
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .bind("0".repeat(64))
        .bind(1_i64)
        .bind(1_i64)
        .execute(&mut *conn)
        .await
        .map(|_| ())
}

#[sqlx::test(migrations = "./migrations")]
async fn recovery_mutation_without_the_session_lock_is_refused(pool: PgPool) {
    let mut conn = pool.acquire().await.expect("connection");
    become_broker(&mut conn).await;

    let error = call_record_published(&mut conn)
        .await
        .expect_err("a recovery call without the session lock must be refused");
    let message = error.to_string();
    assert!(
        message.contains("active startup-recovery session"),
        "expected the session-attestation refusal, got: {message}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn holding_the_recovery_lock_passes_the_session_gate(pool: PgPool) {
    // A dedicated connection so the session-scoped advisory lock lives for the
    // duration of the call, exactly as VcsBrokerRecoverySession does.
    let mut conn = pool.acquire().await.expect("connection");
    become_broker(&mut conn).await;
    let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1, $2)")
        .bind(RECOVERY_LOCK_NAMESPACE)
        .bind(RECOVERY_LOCK_ID)
        .fetch_one(&mut *conn)
        .await
        .expect("acquire the recovery advisory lock");
    assert!(
        acquired,
        "the recovery lock must be free in a fresh test database"
    );

    // The session gate now passes; the call proceeds to its row logic and
    // fails NO_DATA_FOUND (P0002) because no matching publication exists — NOT
    // the session-attestation refusal. That distinguishes "gate passed" from
    // "gate blocked".
    let error = call_record_published(&mut conn)
        .await
        .expect_err("no matching publication row exists");
    let message = error.to_string();
    assert!(
        !message.contains("active startup-recovery session"),
        "the session gate must pass while the lock is held, got: {message}"
    );
    if let sqlx::Error::Database(db) = &error {
        assert_eq!(
            db.code().as_deref(),
            Some("P0002"),
            "expected NO_DATA_FOUND past the gate, got: {message}"
        );
    } else {
        panic!("expected a database error past the gate, got: {message}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn the_session_assertion_is_broker_only(pool: PgPool) {
    // The assertion helper itself is broker-only EXECUTE; a fresh connection
    // that has not assumed the broker role cannot call it. (Superuser test
    // roles bypass grants, so assert the grant metadata directly rather than
    // relying on an EXECUTE denial.)
    let mut conn = pool.acquire().await.expect("connection");
    let grantees: Vec<String> = sqlx::query_scalar(
        "SELECT grantee FROM information_schema.role_routine_grants
          WHERE routine_schema='public'
            AND routine_name='company_vcs_broker_assert_recovery_session'
          ORDER BY grantee",
    )
    .fetch_all(&mut *conn)
    .await
    .expect("grant metadata");
    for grantee in &grantees {
        assert!(
            grantee == "hsm_vcs_broker" || grantee == "hsm_vcs_ledger_owner",
            "unexpected EXECUTE grantee on the recovery-session assertion: {grantee}"
        );
    }
    assert!(
        grantees.iter().any(|g| g == "hsm_vcs_broker"),
        "the broker role must retain EXECUTE on the recovery-session assertion"
    );
}
