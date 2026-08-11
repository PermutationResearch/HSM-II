//! Immutable replay coverage for the authority projections.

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
        .bind(format!("authority-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_agent(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,$3,'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .expect("agent")
}

#[sqlx::test(migrations = "./migrations")]
async fn principal_token_history_fingerprints_escrow_and_repairs_safe_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "token").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let token_hash = "a".repeat(64);
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(&token_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("token");

    sqlx::query(
        "UPDATE company_principal_tokens
            SET last_used_at=clock_timestamp(), status='revoked', revoked_at=clock_timestamp(),
                revoked_by='security-admin', revocation_reason='test rotation'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect("token lifecycle transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_principal_token($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("token replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    let serialized = replay.0 .0.to_string();
    assert!(!serialized.contains(&token_hash));
    assert_eq!(replay.0 .0["token_hash_present"], true);
    assert_eq!(
        replay.0 .0["token_hash_fingerprint"].as_str().map(str::len),
        Some(64)
    );
    assert_eq!(replay.0 .0["status"], "revoked");

    let immutable_hash_error = sqlx::query(
        "UPDATE company_principal_tokens SET token_hash='forbidden-credential-rewrite'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect_err("token credential escrow must be immutable");
    assert_eq!(
        database_code(&immutable_hash_error).as_deref(),
        Some("23514")
    );

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_principal_token_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("token drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let other_company = seed_company(&pool, "foreign").await;
    let mut tenant_tx = pool.begin().await.expect("tenant transaction");
    let configured: String =
        sqlx::query_scalar("SELECT set_config('app.current_company_id',$1,false)")
            .bind(other_company.to_string())
            .fetch_one(&mut *tenant_tx)
            .await
            .expect("tenant context spoof");
    assert_eq!(configured, other_company.to_string());
    let current_context: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
        .fetch_one(&mut *tenant_tx)
        .await
        .expect("read spoofed tenant context");
    assert_eq!(current_context, None);

    // The signed helper is the only accepted way to bind a tenant.  A caller
    // that can write the ordinary custom GUC must not be able to cross the
    // authority boundary by doing so.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(other_company)
        .execute(&mut *tenant_tx)
        .await
        .expect("signed tenant context");
    let current_context: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
        .fetch_one(&mut *tenant_tx)
        .await
        .expect("read signed tenant context");
    assert_eq!(current_context, Some(other_company));
    let foreign_error =
        sqlx::query("SELECT has_drift FROM company_principal_token_projection_drift($1,$2)")
            .bind(company_id)
            .bind(token_id)
            .fetch_one(&mut *tenant_tx)
            .await
            .expect_err("foreign authority reads must be rejected");
    assert_eq!(database_code(&foreign_error).as_deref(), Some("42501"));
    tenant_tx.rollback().await.expect("tenant rollback");

    let live_token_hash = "b".repeat(64);
    let live_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(&live_token_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("live runtime token");

    // Exercise the grants/RLS path with the production runtime role rather
    // than the superuser used by sqlx::test.  Replay/export remain callable
    // through their SECURITY DEFINER boundaries, while direct projection DML
    // and cross-tenant reads stay closed.
    let mut runtime_tx = pool.begin().await.expect("runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *runtime_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *runtime_tx)
        .await
        .expect("runtime signed tenant context");
    let runtime_replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_principal_token($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&mut *runtime_tx)
    .await
    .expect("runtime replay");
    assert_eq!(runtime_replay.1, 2);
    let runtime_head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'principal_token',$2)")
            .bind(company_id)
            .bind(token_id)
            .fetch_one(&mut *runtime_tx)
            .await
            .expect("runtime event head");
    assert_eq!(runtime_head.0["event_count"], 2);
    let cross_tenant_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_principal_tokens WHERE company_id=$1")
            .bind(other_company)
            .fetch_one(&mut *runtime_tx)
            .await
            .expect("runtime RLS read");
    assert_eq!(cross_tenant_rows, 0);
    let discovered: (Uuid, String) =
        sqlx::query_as("SELECT token_id,principal FROM company_find_active_principal_token($1)")
            .bind(&live_token_hash)
            .fetch_one(&mut *runtime_tx)
            .await
            .expect("safe token discovery");
    assert_eq!(discovered, (live_token_id, "owner".to_owned()));
    sqlx::query("SAVEPOINT raw_hash_probe")
        .execute(&mut *runtime_tx)
        .await
        .expect("raw hash savepoint");
    let raw_hash_error = sqlx::query_scalar::<_, String>(
        "SELECT token_hash FROM company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(live_token_id)
    .fetch_one(&mut *runtime_tx)
    .await
    .expect_err("runtime must not read credential escrow");
    assert_eq!(database_code(&raw_hash_error).as_deref(), Some("42501"));
    sqlx::query("ROLLBACK TO SAVEPOINT raw_hash_probe")
        .execute(&mut *runtime_tx)
        .await
        .expect("restore runtime transaction after raw hash probe");
    let runtime_write_error = sqlx::query(
        "UPDATE company_principal_tokens SET status='expired' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(live_token_id)
    .execute(&mut *runtime_tx)
    .await
    .expect_err("runtime direct authority DML");
    assert_eq!(
        database_code(&runtime_write_error).as_deref(),
        Some("42501")
    );
    runtime_tx.rollback().await.expect("runtime rollback");

    sqlx::query("ALTER TABLE company_principal_tokens DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable token triggers");
    sqlx::query("UPDATE company_principal_tokens SET status='active',token_hash='tampered' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(token_id)
        .execute(&pool)
        .await
        .expect("corrupt token projection");
    sqlx::query("ALTER TABLE company_principal_tokens ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("restore token triggers");

    let escrow_error = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'principal_token',$2,$3)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("escrow drift must fail closed");
    assert_eq!(database_code(&escrow_error).as_deref(), Some("23514"));

    sqlx::query("ALTER TABLE company_principal_tokens DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable token triggers again");
    sqlx::query("UPDATE company_principal_tokens SET status='active',token_hash=$1 WHERE company_id=$2 AND id=$3")
        .bind(&token_hash)
        .bind(company_id)
        .bind(token_id)
        .execute(&pool)
        .await
        .expect("restore token escrow while keeping forged status");
    sqlx::query("ALTER TABLE company_principal_tokens ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("restore token triggers again");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'principal_token',$2,$3)")
            .bind(company_id)
            .bind(token_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair token projection");
    assert_eq!(repaired.0["result"]["credential_fields_preserved"], true);

    let safe_row: (String, String) = sqlx::query_as(
        "SELECT status,token_hash FROM company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("repaired token");
    assert_eq!(safe_row, ("revoked".to_owned(), token_hash.clone()));

    let mutation = sqlx::query(
        "UPDATE company_authority_events SET actor='forged'
          WHERE company_id=$1 AND aggregate_kind='principal_token' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect_err("authority history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'principal_token',$2,$3)")
            .bind(company_id)
            .bind(token_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("token checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'principal_token',$2)")
            .bind(company_id)
            .bind(token_id)
            .fetch_one(&pool)
            .await
            .expect("token stream head");
    assert_eq!(head.0["event_count"], 2);

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'principal_token','principal_token_changed.v1',1,
            'company_replay_principal_token','baseline',NULL,NULL,
            'migration:20260810177000')",
    )
    .fetch_one(&pool)
    .await
    .expect("token schema idempotency");
    assert_eq!(registered.0["idempotent"], true);

    sqlx::query("DELETE FROM company_principal_tokens WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(token_id)
        .execute(&pool)
        .await
        .expect("token tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_principal_token($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("token tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);
}

#[sqlx::test(migrations = "./migrations")]
async fn delegation_history_redacts_metadata_and_repairs_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "delegation").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;
    let raw_metadata = json!({
        "api_token": {
            "_redacted": true,
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
            "leaked_secret": "delegation-secret"
        },
        "note": "safe"
    });
    let delegation_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_delegations(
             company_id,grantor,grantee,action_scope,status,expires_at,metadata,
             grantor_kind,grantor_id,grantee_kind,grantee_id,depth,redelegable
         ) VALUES($1,'owner','worker','connectors','active',clock_timestamp()+interval '1 hour',$2,
                  'company_agent',$3,'company_agent',$4,0,true) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(raw_metadata.clone()))
    .bind(owner_id)
    .bind(worker_id)
    .fetch_one(&pool)
    .await
    .expect("delegation");

    sqlx::query(
        "UPDATE company_delegations
            SET status='revoked', revoked_at=clock_timestamp(), revoked_by='owner',
                revocation_reason='operator withdrawal'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect("delegation revoke");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_delegation($1,$2)",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect("delegation replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    let serialized = replay.0 .0.to_string();
    assert!(!serialized.contains("delegation-secret"));
    assert!(!serialized.contains("leaked_secret"));
    assert_eq!(replay.0 .0["metadata"]["api_token"]["_redacted"], true);
    assert_eq!(replay.0 .0["status"], "revoked");

    // A checkpoint is only a cache. Even an administrator who can write the
    // cache table must not be able to make a forged snapshot at the current
    // event head look replay-authoritative.
    let head_event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='delegation' AND aggregate_id=$2
          ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect("delegation event head");
    sqlx::query(
        "INSERT INTO company_aggregate_replay_checkpoints(
             company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,
             snapshot,deleted,request_id,created_by
         ) VALUES($1,'delegation',$2,2,$3,$4,false,$5,'test-forger')",
    )
    .bind(company_id)
    .bind(delegation_id)
    .bind(head_event_id)
    .bind(SqlxJson(json!({})))
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect("forged checkpoint fixture");
    let forged_checkpoint: Option<(Uuid, SqlxJson<Value>, i64, bool, Uuid)> = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id
           FROM company_current_authority_replay_checkpoint($1,'delegation',$2)",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_optional(&pool)
    .await
    .expect("forged checkpoint read");
    assert!(forged_checkpoint.is_none());

    sqlx::query("ALTER TABLE company_delegations DISABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("disable delegation triggers");
    sqlx::query(
        "UPDATE company_delegations SET action_scope='forged' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect("corrupt delegation projection");
    sqlx::query("ALTER TABLE company_delegations ENABLE TRIGGER USER")
        .execute(&pool)
        .await
        .expect("restore delegation triggers");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_delegation_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect("delegation drift");
    assert_eq!(drift, (true, "snapshot_mismatch".to_owned()));

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'delegation',$2,$3)")
            .bind(company_id)
            .bind(delegation_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair delegation projection");
    assert_eq!(repaired.0["result"]["repaired"], true);

    let status: String =
        sqlx::query_scalar("SELECT status FROM company_delegations WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(delegation_id)
            .fetch_one(&pool)
            .await
            .expect("repaired delegation");
    assert_eq!(status, "revoked");
    let repaired_metadata: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT metadata FROM company_delegations WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect("repaired delegation metadata");
    assert_eq!(repaired_metadata.0, raw_metadata);

    let mutation = sqlx::query(
        "DELETE FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='delegation' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect_err("authority events must reject deletion");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn nested_delegation_cascade_keeps_each_tombstone_in_history(pool: PgPool) {
    let company_id = seed_company(&pool, "delegation-cascade").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let manager_id = seed_agent(&pool, company_id, "manager", "manager").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;
    sqlx::query("UPDATE company_agents SET reports_to=$1 WHERE company_id=$2 AND id=$3")
        .bind(manager_id)
        .bind(company_id)
        .bind(worker_id)
        .execute(&pool)
        .await
        .expect("worker reports to manager");

    let root_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_delegations(
             company_id,grantor,grantee,action_scope,status,expires_at,metadata,
             grantor_kind,grantor_id,grantee_kind,grantee_id,depth,redelegable
         ) VALUES($1,'owner','manager','tasks','active',clock_timestamp()+interval '1 hour','{}'::jsonb,
                  'company_agent',$2,'company_agent',$3,0,true) RETURNING id",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(manager_id)
    .fetch_one(&pool)
    .await
    .expect("root delegation");
    let child_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_delegations(
             company_id,grantor,grantee,action_scope,status,expires_at,metadata,
             grantor_kind,grantor_id,grantee_kind,grantee_id,parent_delegation_id,depth,redelegable
         ) VALUES($1,'manager','worker','tasks','active',clock_timestamp()+interval '30 minutes','{}'::jsonb,
                  'company_agent',$2,'company_agent',$3,$4,1,false) RETURNING id",
    )
    .bind(company_id)
    .bind(manager_id)
    .bind(worker_id)
    .bind(root_id)
    .fetch_one(&pool)
    .await
    .expect("nested delegation");

    sqlx::query("DELETE FROM company_delegations WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(root_id)
        .execute(&pool)
        .await
        .expect("cascade delete root delegation");

    let projection_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_delegations WHERE company_id=$1 AND id IN ($2,$3)",
    )
    .bind(company_id)
    .bind(root_id)
    .bind(child_id)
    .fetch_one(&pool)
    .await
    .expect("projection count");
    assert_eq!(
        projection_rows, 0,
        "the cascade removes disposable projections"
    );

    for delegation_id in [root_id, child_id] {
        let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
            "SELECT snapshot,aggregate_version,deleted
               FROM company_replay_delegation($1,$2)",
        )
        .bind(company_id)
        .bind(delegation_id)
        .fetch_one(&pool)
        .await
        .expect("nested delegation tombstone replay");
        assert!(replay.0.is_none());
        assert_eq!(replay.1, 2, "baseline plus tombstone for {delegation_id}");
        assert!(replay.2);

        let event_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_authority_events
              WHERE company_id=$1 AND aggregate_kind='delegation' AND aggregate_id=$2",
        )
        .bind(company_id)
        .bind(delegation_id)
        .fetch_one(&pool)
        .await
        .expect("nested delegation event count");
        assert_eq!(
            event_count, 2,
            "each deleted aggregate retains its own history"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn authority_terminal_states_cannot_resurrect(pool: PgPool) {
    let company_id = seed_company(&pool, "terminal").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;

    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner','terminal-token','active','owner','company_agent',$2)
         RETURNING id",
    )
    .bind(company_id)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("terminal token");
    sqlx::query(
        "UPDATE company_principal_tokens
            SET status='revoked', revoked_at=clock_timestamp(), revoked_by='owner'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect("revoke token");
    let token_resurrection = sqlx::query(
        "UPDATE company_principal_tokens SET status='active'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect_err("revoked token must stay terminal");
    assert_eq!(database_code(&token_resurrection).as_deref(), Some("23514"));
    let token_status: String =
        sqlx::query_scalar("SELECT snapshot->>'status' FROM company_replay_principal_token($1,$2)")
            .bind(company_id)
            .bind(token_id)
            .fetch_one(&pool)
            .await
            .expect("token terminal replay");
    assert_eq!(token_status, "revoked");

    let terminal_token_expiry = sqlx::query(
        "UPDATE company_principal_tokens
            SET expires_at=clock_timestamp()+interval '1 hour'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect_err("terminal expiry rewrite must fail");
    assert_eq!(
        database_code(&terminal_token_expiry).as_deref(),
        Some("23514")
    );

    let terminal_token_reason = sqlx::query(
        "UPDATE company_principal_tokens
            SET revocation_reason='forged terminal evidence'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(token_id)
    .execute(&pool)
    .await
    .expect_err("terminal revocation evidence must be immutable");
    assert_eq!(
        database_code(&terminal_token_reason).as_deref(),
        Some("23514")
    );

    let delegation_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_delegations(
             company_id,grantor,grantee,action_scope,status,expires_at,metadata,
             grantor_kind,grantor_id,grantee_kind,grantee_id,depth,redelegable
         ) VALUES($1,'owner','worker','terminal','active',clock_timestamp()+interval '1 hour','{}'::jsonb,
                  'company_agent',$2,'company_agent',$3,0,false) RETURNING id",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .fetch_one(&pool)
    .await
    .expect("terminal delegation");
    sqlx::query(
        "UPDATE company_delegations
            SET status='expired'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect("expire delegation");
    let delegation_resurrection = sqlx::query(
        "UPDATE company_delegations SET status='active'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect_err("expired delegation must stay terminal");
    assert_eq!(
        database_code(&delegation_resurrection).as_deref(),
        Some("23514")
    );
    let delegation_status: String =
        sqlx::query_scalar("SELECT snapshot->>'status' FROM company_replay_delegation($1,$2)")
            .bind(company_id)
            .bind(delegation_id)
            .fetch_one(&pool)
            .await
            .expect("delegation terminal replay");
    assert_eq!(delegation_status, "expired");

    let terminal_delegation_scope = sqlx::query(
        "UPDATE company_delegations SET action_scope='forged'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect_err("terminal delegation scope must be immutable");
    assert_eq!(
        database_code(&terminal_delegation_scope).as_deref(),
        Some("23514")
    );

    let terminal_delegation_expiry = sqlx::query(
        "UPDATE company_delegations
            SET expires_at=clock_timestamp()+interval '1 hour'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect_err("terminal delegation lifetime must be immutable");
    assert_eq!(
        database_code(&terminal_delegation_expiry).as_deref(),
        Some("23514")
    );

    let terminal_delegation_metadata = sqlx::query(
        r#"UPDATE company_delegations SET metadata='{"forged":true}'::jsonb
          WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(delegation_id)
    .execute(&pool)
    .await
    .expect_err("terminal delegation metadata must be immutable");
    assert_eq!(
        database_code(&terminal_delegation_metadata).as_deref(),
        Some("23514")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn authority_display_resolution_survives_registry_rename(pool: PgPool) {
    let company_id = seed_company(&pool, "rename").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let token_hash = "c".repeat(64);
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3)
         RETURNING id",
    )
    .bind(company_id)
    .bind(&token_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("rename token");

    sqlx::query(
        "UPDATE company_agents SET name='owner-renamed'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("registry rename");

    let mut runtime_tx = pool.begin().await.expect("runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *runtime_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *runtime_tx)
        .await
        .expect("tenant context");
    let discovered: (Uuid, String) =
        sqlx::query_as("SELECT token_id,principal FROM company_find_active_principal_token($1)")
            .bind(&token_hash)
            .fetch_one(&mut *runtime_tx)
            .await
            .expect("renamed identity remains discoverable");
    assert_eq!(discovered, (token_id, "owner-renamed".to_owned()));
    runtime_tx.rollback().await.expect("runtime rollback");
}

#[sqlx::test(migrations = "./migrations")]
async fn authority_rotated_parent_delete_keeps_lineage_evidence(pool: PgPool) {
    let company_id = seed_company(&pool, "rotation-lineage").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let parent_hash = "d".repeat(64);
    let child_hash = "e".repeat(64);
    let parent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3)
         RETURNING id",
    )
    .bind(company_id)
    .bind(&parent_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("rotation parent");
    let child_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id,rotated_from
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3,$4)
         RETURNING id",
    )
    .bind(company_id)
    .bind(&child_hash)
    .bind(owner_id)
    .bind(parent_id)
    .fetch_one(&pool)
    .await
    .expect("rotation child");

    sqlx::query("DELETE FROM company_principal_tokens WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(parent_id)
        .execute(&pool)
        .await
        .expect("parent deletion uses the narrow FK lineage path");

    let child_lineage: Option<Uuid> = sqlx::query_scalar(
        "SELECT rotated_from FROM company_principal_tokens
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(child_id)
    .fetch_one(&pool)
    .await
    .expect("child projection");
    assert_eq!(child_lineage, None);

    let child_events: (SqlxJson<Value>, SqlxJson<Value>) = sqlx::query_as(
        "SELECT from_snapshot,snapshot FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='principal_token' AND aggregate_id=$2
            AND aggregate_version=2",
    )
    .bind(company_id)
    .bind(child_id)
    .fetch_one(&pool)
    .await
    .expect("child lineage transition");
    assert_eq!(
        child_events.0 .0["rotated_from"],
        json!(parent_id.to_string())
    );
    assert!(child_events.1 .0["rotated_from"].is_null());

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_principal_token_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(child_id)
    .fetch_one(&pool)
    .await
    .expect("lineage drift");
    assert_eq!(drift, (false, "in_sync_lineage_parent_deleted".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn authority_lifecycle_routines_require_matching_tenant_context(pool: PgPool) {
    let company_id = seed_company(&pool, "context-owner").await;
    let other_company = seed_company(&pool, "context-other").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner','context-token','active','owner','company_agent',$2)
         RETURNING id",
    )
    .bind(company_id)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("context token");

    let display_mismatch = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM company_principal_token_issue(
             $1,'not-owner',$2,1::bigint,'owner','company_agent',$3)",
    )
    .bind(company_id)
    .bind("f".repeat(64))
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect_err("token issue must bind the display to the identity id");
    assert_eq!(database_code(&display_mismatch).as_deref(), Some("42501"));

    let mut runtime_tx = pool.begin().await.expect("runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *runtime_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(other_company)
        .execute(&mut *runtime_tx)
        .await
        .expect("other tenant context");

    let revoke_error = sqlx::query_scalar::<_, i64>(
        "SELECT company_principal_token_revoke($1,$2,'operator','cross-tenant')",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&mut *runtime_tx)
    .await
    .expect_err("token lifecycle must reject a mismatched tenant");
    assert_eq!(database_code(&revoke_error).as_deref(), Some("42501"));
    runtime_tx.rollback().await.expect("runtime rollback");

    let mut runtime_tx = pool.begin().await.expect("second runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *runtime_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(other_company)
        .execute(&mut *runtime_tx)
        .await
        .expect("other tenant context");
    let sweep_error = sqlx::query_scalar::<_, i64>("SELECT company_delegation_expire_sweep($1)")
        .bind(company_id)
        .fetch_one(&mut *runtime_tx)
        .await
        .expect_err("delegation lifecycle must reject a mismatched tenant");
    assert_eq!(database_code(&sweep_error).as_deref(), Some("42501"));
    runtime_tx
        .rollback()
        .await
        .expect("second runtime rollback");

    let mut lock_tx = pool.begin().await.expect("lock runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *lock_tx)
        .await
        .expect("lock runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(other_company)
        .execute(&mut *lock_tx)
        .await
        .expect("lock other tenant context");
    let lock_error = sqlx::query_scalar::<_, Option<String>>(
        "SELECT company_principal_token_lock_for_rotation($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&mut *lock_tx)
    .await
    .expect_err("authority lock must reject a mismatched tenant");
    assert_eq!(database_code(&lock_error).as_deref(), Some("42501"));
    lock_tx.rollback().await.expect("lock runtime rollback");

    let mut legacy_tx = pool.begin().await.expect("legacy runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *legacy_tx)
        .await
        .expect("legacy runtime role");
    let legacy_error = sqlx::query_scalar::<_, i64>(
        "SELECT company_principal_token_revoke_legacy_v18($1,$2,'operator','legacy')",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&mut *legacy_tx)
    .await
    .expect_err("legacy routine must not remain callable by runtime");
    assert_eq!(database_code(&legacy_error).as_deref(), Some("42501"));
    legacy_tx.rollback().await.expect("legacy runtime rollback");
}

#[sqlx::test(migrations = "./migrations")]
async fn lifecycle_actor_must_resolve_to_an_active_registry_identity(pool: PgPool) {
    let company_id = seed_company(&pool, "actor-binding").await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;

    let first_token_hash = "c".repeat(64);
    let first_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(&first_token_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("first token");

    let forged_revoke = sqlx::query_scalar::<_, i64>(
        "SELECT company_principal_token_revoke($1,$2,'forged-actor','test')",
    )
    .bind(company_id)
    .bind(first_token_id)
    .fetch_one(&pool)
    .await
    .expect_err("forged token revoke actor must be rejected");
    assert_eq!(database_code(&forged_revoke).as_deref(), Some("42501"));
    let first_status: String = sqlx::query_scalar(
        "SELECT status FROM company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(first_token_id)
    .fetch_one(&pool)
    .await
    .expect("first token status");
    assert_eq!(first_status, "active");
    let revoked: i64 =
        sqlx::query_scalar("SELECT company_principal_token_revoke($1,$2,'owner','test')")
            .bind(company_id)
            .bind(first_token_id)
            .fetch_one(&pool)
            .await
            .expect("registered token revoke actor");
    assert_eq!(revoked, 1);

    let second_token_hash = "d".repeat(64);
    let second_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'owner',$2,'active','owner','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(&second_token_hash)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("second token");
    let forged_rotate = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM company_principal_token_rotate($1,$2,$3,'forged-actor')",
    )
    .bind(company_id)
    .bind(second_token_id)
    .bind("e".repeat(64))
    .fetch_one(&pool)
    .await
    .expect_err("forged token rotate actor must be rejected");
    assert_eq!(database_code(&forged_rotate).as_deref(), Some("42501"));

    let rotated_token_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_principal_token_rotate($1,$2,$3,'owner')")
            .bind(company_id)
            .bind(second_token_id)
            .bind("f".repeat(64))
            .fetch_one(&pool)
            .await
            .expect("registered token rotate actor");
    let (old_status, rotated_from): (String, Option<Uuid>) = sqlx::query_as(
        "SELECT old.status, fresh.rotated_from
           FROM company_principal_tokens AS old
           JOIN company_principal_tokens AS fresh ON fresh.id=$3
          WHERE old.id=$2 AND old.company_id=$1",
    )
    .bind(company_id)
    .bind(second_token_id)
    .bind(rotated_token_id)
    .fetch_one(&pool)
    .await
    .expect("rotation lifecycle evidence");
    assert_eq!(old_status, "revoked");
    assert_eq!(rotated_from, Some(second_token_id));

    let delegation_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_delegation_grant(
             $1,'owner','worker','work_packages:actor-binding',1,'{}'::jsonb,
             'company_agent',$2,'company_agent',$3)",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .fetch_one(&pool)
    .await
    .expect("delegation");
    let forged_delegation_revoke = sqlx::query_scalar::<_, i64>(
        "SELECT company_delegation_revoke($1,$2,'forged-actor','test')",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&pool)
    .await
    .expect_err("forged delegation revoke actor must be rejected");
    assert_eq!(
        database_code(&forged_delegation_revoke).as_deref(),
        Some("42501")
    );
    let changed: i64 = sqlx::query_scalar("SELECT company_delegation_revoke($1,$2,'owner','test')")
        .bind(company_id)
        .bind(delegation_id)
        .fetch_one(&pool)
        .await
        .expect("registered delegation revoke actor");
    assert_eq!(changed, 1);
}
