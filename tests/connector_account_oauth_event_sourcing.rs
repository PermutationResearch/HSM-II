//! Credential-safe immutable replay coverage for connector accounts and OAuth state.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("connector-safe-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn connector_account_history_redacts_secrets_and_repairs_safe_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "account").await;
    let account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO connector_accounts(
             company_id,provider,account_ref,status,config_meta,scopes,auth_state,
             refresh_token,access_token_hint,token_refresh_status
         ) VALUES($1,'github','primary','active',$2,$3,$4,'refresh-secret','hint','ok')
         RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(
        json!({"region":"us-east","api_key":"config-secret"}),
    ))
    .bind(SqlxJson(json!(["repo:read"])))
    .bind(SqlxJson(
        json!({"access_token":"access-secret","nested":{"token":"nested-secret"}}),
    ))
    .fetch_one(&pool)
    .await
    .expect("connector account");

    sqlx::query(
        "UPDATE connector_accounts SET status='needs_reconsent', auth_state=$1,
                refresh_token='refresh-secret-2', token_refresh_status='needs_reconsent'
          WHERE company_id=$2 AND id=$3",
    )
    .bind(SqlxJson(json!({"access_token":"access-secret-2"})))
    .bind(company_id)
    .bind(account_id)
    .execute(&pool)
    .await
    .expect("connector account transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_connector_account($1,$2)",
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("connector account replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    let serialized = replay.0 .0.to_string();
    for secret in [
        "access-secret",
        "access-secret-2",
        "refresh-secret",
        "refresh-secret-2",
        "nested-secret",
    ] {
        assert!(!serialized.contains(secret), "ledger leaked {secret}");
    }
    assert_eq!(replay.0 .0["status"], "needs_reconsent");
    assert_eq!(replay.0 .0["auth_state_present"], true);
    assert_eq!(replay.0 .0["refresh_token_present"], true);
    assert_eq!(
        replay.0 .0["auth_state_digest"].as_str().map(str::len),
        Some(64)
    );

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_connector_account_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("connector account drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    sqlx::query("ALTER TABLE connector_accounts DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable account triggers");
    sqlx::query("UPDATE connector_accounts SET status='forged' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("corrupt account projection");
    sqlx::query("ALTER TABLE connector_accounts ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("restore account triggers");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'connector_account',$2,$3)")
            .bind(company_id)
            .bind(account_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair account projection");
    assert_eq!(repaired.0["idempotent"], false);
    assert_eq!(repaired.0["result"]["credential_fields_preserved"], true);

    let safe_state: (String, SqlxJson<Value>, String) = sqlx::query_as(
        "SELECT status,auth_state,refresh_token FROM connector_accounts WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("repaired account");
    assert_eq!(safe_state.0, "needs_reconsent");
    assert_eq!(safe_state.1 .0["access_token"], "access-secret-2");
    assert_eq!(safe_state.2, "refresh-secret-2");

    let mutation = sqlx::query(
        "UPDATE company_connector_account_events SET actor='forged'
          WHERE company_id=$1 AND account_id=$2",
    )
    .bind(company_id)
    .bind(account_id)
    .execute(&pool)
    .await
    .expect_err("connector account ledger must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'connector_account',$2,$3)")
            .bind(company_id)
            .bind(account_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("account checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'connector_account',$2)")
            .bind(company_id)
            .bind(account_id)
            .fetch_one(&pool)
            .await
            .expect("account head");
    assert_eq!(head.0["event_count"], 2);

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'connector_account','connector_account_changed.v1',1,
            'company_replay_connector_account','baseline',NULL,NULL,
            'migration:20260810176000')",
    )
    .fetch_one(&pool)
    .await
    .expect("account schema idempotency");
    assert_eq!(registered.0["idempotent"], true);

    sqlx::query("DELETE FROM connector_accounts WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(account_id)
        .execute(&pool)
        .await
        .expect("account tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_connector_account($1,$2)",
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("account tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);

    let empty_account_id: Uuid = sqlx::query_scalar(
        "INSERT INTO connector_accounts(company_id,provider,account_ref,auth_state)
         VALUES($1,'slack','no-secret',$2) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(json!({})))
    .fetch_one(&pool)
    .await
    .expect("account without refresh secret");
    let empty_snapshot: SqlxJson<Value> =
        sqlx::query_scalar("SELECT snapshot FROM company_replay_connector_account($1,$2)")
            .bind(company_id)
            .bind(empty_account_id)
            .fetch_one(&pool)
            .await
            .expect("empty account replay");
    assert_eq!(empty_snapshot.0["refresh_token_present"], false);
    assert!(empty_snapshot.0["refresh_token_digest"].is_null());
}

#[sqlx::test(migrations = "./migrations")]
async fn oauth_state_history_redacts_state_and_rejects_escrow_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "oauth").await;
    let state_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_connector_oauth_states(
             company_id,state_id,oauth_state,callback_verified,connected,token_meta
         ) VALUES($1,'oauth-state-1','oauth-secret',false,false,$2)
         RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(
        json!({"access_token":"oauth-token","scope":"repo"}),
    ))
    .fetch_one(&pool)
    .await
    .expect("oauth state");

    sqlx::query(
        "UPDATE company_connector_oauth_states
            SET callback_verified=true, connected=true, callback_error='provider rejected oauth-token'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(state_id)
    .execute(&pool)
    .await
    .expect("oauth transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_connector_oauth_state($1,$2)",
    )
    .bind(company_id)
    .bind(state_id)
    .fetch_one(&pool)
    .await
    .expect("oauth replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    let serialized = replay.0 .0.to_string();
    for secret in ["oauth-secret", "oauth-token"] {
        assert!(!serialized.contains(secret), "ledger leaked {secret}");
    }
    assert_eq!(replay.0 .0["connected"], true);
    assert_eq!(
        replay.0 .0["oauth_state_digest"].as_str().map(str::len),
        Some(64)
    );

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_connector_oauth_state_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(state_id)
    .fetch_one(&pool)
    .await
    .expect("oauth drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    sqlx::query("ALTER TABLE company_connector_oauth_states DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable oauth triggers");
    sqlx::query("UPDATE company_connector_oauth_states SET oauth_state='different-secret' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(state_id)
        .execute(&pool)
        .await
        .expect("corrupt oauth escrow");
    sqlx::query("ALTER TABLE company_connector_oauth_states ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("restore oauth triggers");

    let repair = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'connector_oauth_state',$2,$3)",
    )
    .bind(company_id)
    .bind(state_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("escrow drift must fail closed");
    assert_eq!(database_code(&repair).as_deref(), Some("23514"));

    let head: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_export_event_stream_head($1,'connector_oauth_state',$2)",
    )
    .bind(company_id)
    .bind(state_id)
    .fetch_one(&pool)
    .await
    .expect("oauth head");
    assert_eq!(head.0["event_count"], 2);
}
