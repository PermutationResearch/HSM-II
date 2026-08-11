//! Runtime authority events must participate in the cross-ledger command envelope.

use sqlx::PgPool;
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name)
         VALUES($1,'authority-command-provenance') RETURNING id",
    )
    .bind(format!("authority-command-provenance-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("company")
}

async fn seed_agent(pool: &PgPool, company_id: Uuid, name: &str, role: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,$2,$3,'active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .bind(role)
    .fetch_one(pool)
    .await
    .expect("agent")
}

async fn seed_token(
    pool: &PgPool,
    company_id: Uuid,
    principal: &str,
    principal_id: Uuid,
    token_hash: &str,
) {
    sqlx::query(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,$2,$3,'active',$2,'company_agent',$4)",
    )
    .bind(company_id)
    .bind(principal)
    .bind(token_hash)
    .bind(principal_id)
    .execute(pool)
    .await
    .expect("token");
}

#[sqlx::test(migrations = "./migrations")]
async fn authenticated_runtime_authority_events_bind_complete_command_identity(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let owner_id = seed_agent(&pool, company_id, "owner", "owner").await;
    let worker_id = seed_agent(&pool, company_id, "worker", "worker").await;
    let owner_hash = "a".repeat(64);
    seed_token(&pool, company_id, "owner", owner_id, &owner_hash).await;

    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();
    let mut runtime_tx = pool.begin().await.expect("runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *runtime_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *runtime_tx)
        .await
        .expect("signed tenant context");
    for (setting, value) in [
        ("hsm.event_causation_id", causation_id.to_string()),
        ("hsm.event_correlation_id", correlation_id.to_string()),
        (
            "hsm.event_idempotency_key",
            "authority-command-1".to_owned(),
        ),
    ] {
        sqlx::query("SELECT set_config($1,$2,true)")
            .bind(setting)
            .bind(value)
            .execute(&mut *runtime_tx)
            .await
            .expect("event command setting");
    }

    let delegation_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_delegation_grant_authenticated(
             $1,'owner','worker','company_os:tasks',1::bigint,'{}'::jsonb,
             'company_agent',$2,'company_agent',$3,NULL,false,$4)",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .bind(&owner_hash)
    .fetch_one(&mut *runtime_tx)
    .await
    .expect("authenticated runtime delegation");

    let (event_causation, event_correlation, event_key): (Uuid, Uuid, String) = sqlx::query_as(
        "SELECT causation_id,correlation_id,idempotency_key
           FROM company_authority_events
          WHERE company_id=$1 AND aggregate_kind='delegation' AND aggregate_id=$2
          ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(delegation_id)
    .fetch_one(&mut *runtime_tx)
    .await
    .expect("authority event provenance");
    assert_eq!(event_causation, causation_id);
    assert_eq!(event_correlation, correlation_id);
    assert_eq!(event_key, "authority-command-1");

    let (envelope_count, binding_count): (i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT count(*) FROM company_event_command_envelopes
               WHERE company_id=$1 AND idempotency_key='authority-command-1'),
             (SELECT count(*) FROM company_event_command_bindings
               WHERE company_id=$1 AND idempotency_key='authority-command-1')",
    )
    .bind(company_id)
    .fetch_one(&mut *runtime_tx)
    .await
    .expect("command envelope binding");
    assert_eq!(envelope_count, 1);
    assert_eq!(binding_count, 1);

    runtime_tx.commit().await.expect("commit runtime authority");

    // Without the signed caller context, command identity remains unavailable
    // to runtime authority writes; the legacy wrapper is still fail-closed.
    let mut unbound_tx = pool.begin().await.expect("unbound runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *unbound_tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *unbound_tx)
        .await
        .expect("signed tenant context");
    for (setting, value) in [
        ("hsm.event_causation_id", Uuid::new_v4().to_string()),
        ("hsm.event_correlation_id", Uuid::new_v4().to_string()),
        (
            "hsm.event_idempotency_key",
            "authority-command-forged".to_owned(),
        ),
    ] {
        sqlx::query("SELECT set_config($1,$2,true)")
            .bind(setting)
            .bind(value)
            .execute(&mut *unbound_tx)
            .await
            .expect("unbound event setting");
    }
    let unbound = sqlx::query(
        "SELECT company_delegation_grant(
             $1,'owner','worker','company_os:tasks',1::bigint,'{}'::jsonb,
             'company_agent',$2,'company_agent',$3,NULL,false)",
    )
    .bind(company_id)
    .bind(owner_id)
    .bind(worker_id)
    .execute(&mut *unbound_tx)
    .await
    .expect_err("legacy runtime authority grant must remain closed");
    assert_eq!(database_code(&unbound).as_deref(), Some("42501"));
    unbound_tx
        .rollback()
        .await
        .expect("rollback unbound runtime");
}
