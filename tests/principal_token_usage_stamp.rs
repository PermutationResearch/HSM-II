//! Principal-token authentication stamps usage only when the stamp records
//! something (migration 20261015230000).
//!
//! `last_used_at` is part of the authority snapshot, so each stamp appends a
//! `principal_token_changed.v1` event. Before the debounce, every request with
//! a token appended one and serialized on the token row; the operating database
//! accumulated 1.88M such events. These tests pin the debounce and the three
//! cases that must still stamp: a retry key the ledger can see, a registry
//! rename, and a use older than the window.

use sqlx::{PgPool, Postgres, Transaction};
use std::time::Duration;
use uuid::Uuid;

struct Token {
    company_id: Uuid,
    agent_id: Uuid,
    token_id: Uuid,
    hash: String,
}

async fn seed_token(pool: &PgPool, label: &str) -> Token {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("usage-stamp-{label}-{}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .expect("company");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("agent");
    let hash = format!(
        "{:032x}{:032x}",
        Uuid::new_v4().as_u128(),
        Uuid::new_v4().as_u128()
    );
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3)
         RETURNING id",
    )
    .bind(company_id)
    .bind(&hash)
    .bind(agent_id)
    .fetch_one(pool)
    .await
    .expect("token");
    Token {
        company_id,
        agent_id,
        token_id,
        hash,
    }
}

async fn token_events(pool: &PgPool, token: &Token) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='principal_token' AND aggregate_id=$2",
    )
    .bind(token.company_id)
    .bind(token.token_id)
    .fetch_one(pool)
    .await
    .expect("count token events")
}

/// Open a runtime-role transaction and authenticate with usage stamping, the
/// way `verify_principal_token_tx` does. The caller commits or rolls back.
async fn begin_authenticated<'a>(
    pool: &'a PgPool,
    token: &Token,
) -> (Transaction<'a, Postgres>, Option<String>) {
    let mut tx = pool.begin().await.expect("begin");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *tx)
        .await
        .expect("runtime role");
    let principal: Option<String> = sqlx::query_scalar(
        "SELECT principal FROM company_authenticate_principal_token($1,$2,TRUE)",
    )
    .bind(token.company_id)
    .bind(&token.hash)
    .fetch_optional(&mut *tx)
    .await
    .expect("authenticate");
    (tx, principal)
}

async fn authenticate(pool: &PgPool, token: &Token) -> Option<String> {
    let (tx, principal) = begin_authenticated(pool, token).await;
    tx.commit().await.expect("commit authentication");
    principal
}

#[sqlx::test(migrations = "./migrations")]
async fn repeated_authentication_within_the_window_records_one_usage_event(pool: PgPool) {
    let token = seed_token(&pool, "repeat").await;
    let before = token_events(&pool, &token).await;

    for _ in 0..5 {
        assert_eq!(authenticate(&pool, &token).await.as_deref(), Some("owner"));
    }

    assert_eq!(
        token_events(&pool, &token).await - before,
        1,
        "five authentications inside the window must append exactly one usage event"
    );
    let stamped: bool = sqlx::query_scalar(
        "SELECT last_used_at IS NOT NULL FROM company_principal_tokens WHERE id=$1",
    )
    .bind(token.token_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(stamped, "the first authentication must still record usage");
}

#[sqlx::test(migrations = "./migrations")]
async fn authentication_within_the_window_does_not_wait_for_an_open_request(pool: PgPool) {
    let token = seed_token(&pool, "no-wait").await;
    authenticate(&pool, &token).await.expect("first use stamps");

    let (open_request, principal) = begin_authenticated(&pool, &token).await;
    assert_eq!(principal.as_deref(), Some("owner"));

    let second = tokio::time::timeout(Duration::from_secs(2), authenticate(&pool, &token)).await;
    assert_eq!(
        second.expect("a second request on the same token must not wait for the first to commit"),
        Some("owner".to_owned())
    );
    open_request.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn revocation_still_waits_for_an_open_request_and_then_refuses(pool: PgPool) {
    let token = seed_token(&pool, "revoke").await;
    authenticate(&pool, &token).await.expect("first use stamps");
    let (open_request, principal) = begin_authenticated(&pool, &token).await;
    assert_eq!(principal.as_deref(), Some("owner"));

    let revoke_pool = pool.clone();
    let token_id = token.token_id;
    let revoke = tokio::spawn(async move {
        sqlx::query(
            "UPDATE company_principal_tokens SET status='revoked',revoked_at=clock_timestamp() WHERE id=$1",
        )
        .bind(token_id)
        .execute(&revoke_pool)
        .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !revoke.is_finished(),
        "revocation must wait for the request that authenticated before it"
    );
    open_request.commit().await.unwrap();
    revoke
        .await
        .unwrap()
        .expect("revocation completes after the request");

    assert_eq!(
        authenticate(&pool, &token).await,
        None,
        "a revoked token must not authenticate"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_visible_retry_key_still_stamps_and_a_replay_collides(pool: PgPool) {
    let token = seed_token(&pool, "keyed").await;
    authenticate(&pool, &token).await.expect("first use stamps");
    let before = token_events(&pool, &token).await;

    // The sqlx::test session is a superuser, which the authority trigger
    // trusts to supply the retry key, so the key reaches the ledger.
    let keyed = |pool: PgPool, company_id: Uuid, hash: String| async move {
        let mut tx = pool.begin().await.expect("begin keyed");
        sqlx::query("SELECT set_config('hsm.event_idempotency_key','usage-stamp-retry',true)")
            .execute(&mut *tx)
            .await
            .expect("retry key");
        let result = sqlx::query_scalar::<_, String>(
            "SELECT principal FROM company_authenticate_principal_token($1,$2,TRUE)",
        )
        .bind(company_id)
        .bind(hash)
        .fetch_optional(&mut *tx)
        .await;
        match result {
            Ok(principal) => {
                tx.commit().await.expect("commit keyed");
                Ok(principal)
            }
            Err(error) => Err(error),
        }
    };

    let first = keyed(pool.clone(), token.company_id, token.hash.clone())
        .await
        .expect("first keyed request");
    assert_eq!(first.as_deref(), Some("owner"));
    assert_eq!(
        token_events(&pool, &token).await - before,
        1,
        "a keyed request inside the window must still append its usage event"
    );

    let replay = keyed(pool.clone(), token.company_id, token.hash.clone())
        .await
        .expect_err("replaying the key must collide");
    assert_eq!(
        replay
            .as_database_error()
            .and_then(|error| error.constraint()),
        Some("company_authority_events_idempotency_uq")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_registry_rename_is_recorded_inside_the_window(pool: PgPool) {
    let token = seed_token(&pool, "rename").await;
    authenticate(&pool, &token).await.expect("first use stamps");
    sqlx::query("UPDATE company_agents SET name='owner-renamed' WHERE id=$1")
        .bind(token.agent_id)
        .execute(&pool)
        .await
        .unwrap();
    let before = token_events(&pool, &token).await;

    assert_eq!(
        authenticate(&pool, &token).await.as_deref(),
        Some("owner-renamed")
    );

    let stored: String =
        sqlx::query_scalar("SELECT principal FROM company_principal_tokens WHERE id=$1")
            .bind(token.token_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored, "owner-renamed");
    assert_eq!(token_events(&pool, &token).await - before, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_use_older_than_the_window_is_refreshed(pool: PgPool) {
    let token = seed_token(&pool, "stale").await;
    sqlx::query(
        "UPDATE company_principal_tokens SET last_used_at=clock_timestamp()-interval '2 minutes' WHERE id=$1",
    )
    .bind(token.token_id)
    .execute(&pool)
    .await
    .unwrap();
    let before = token_events(&pool, &token).await;

    assert_eq!(authenticate(&pool, &token).await.as_deref(), Some("owner"));

    let fresh: bool = sqlx::query_scalar(
        "SELECT last_used_at > clock_timestamp()-interval '10 seconds' FROM company_principal_tokens WHERE id=$1",
    )
    .bind(token.token_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(fresh, "a stale stamp must be refreshed");
    assert_eq!(token_events(&pool, &token).await - before, 1);
}
