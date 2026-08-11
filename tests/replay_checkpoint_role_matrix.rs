//! Role-separated evidence for replay checkpoints and projection repair.
//!
//! Canonical history is readable through the runtime/read-only lanes, while
//! checkpoint writes and cache repair stay with the explicit admin lane.  The
//! test assumes the production role contract rather than relying on the
//! superuser that `sqlx::test` uses to create the fixture database.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("replay-role-matrix-{}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .expect("company");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'role-owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("owner agent");
    (company_id, agent_id)
}

async fn seed_token(pool: &PgPool, company_id: Uuid, agent_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'role-owner',$2,'active','role-matrix','company_agent',$3)
         RETURNING id",
    )
    .bind(company_id)
    .bind("f".repeat(64))
    .bind(agent_id)
    .fetch_one(pool)
    .await
    .expect("principal token")
}

async fn assert_admin_can_checkpoint_and_repair(pool: &PgPool, company_id: Uuid, token_id: Uuid) {
    let mut tx = pool.begin().await.expect("admin transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_admin'")
        .execute(&mut *tx)
        .await
        .expect("admin role");

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'principal_token',$2,$3)")
            .bind(company_id)
            .bind(token_id)
            .bind(Uuid::new_v4())
            .fetch_one(&mut *tx)
            .await
            .expect("admin checkpoint");
    assert_eq!(checkpoint.0["aggregate_kind"], "principal_token");
    assert_eq!(checkpoint.0["aggregate_id"], token_id.to_string());

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'principal_token',$2,$3)")
            .bind(company_id)
            .bind(token_id)
            .bind(Uuid::new_v4())
            .fetch_one(&mut *tx)
            .await
            .expect("admin projection repair");
    assert_eq!(repaired.0["aggregate_kind"], "principal_token");
    tx.commit().await.expect("admin commit");
}

async fn assert_runtime_or_readonly_can_read_but_not_repair(
    pool: &PgPool,
    role: &str,
    company_id: Uuid,
    token_id: Uuid,
) {
    let mut tx = pool.begin().await.expect("role transaction");
    sqlx::query(&format!("SET LOCAL SESSION AUTHORIZATION '{role}'"))
        .execute(&mut *tx)
        .await
        .expect("read role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("tenant context");

    let current: Option<(Uuid, i64, bool)> = sqlx::query_as(
        "SELECT checkpoint_id,aggregate_version,deleted
           FROM company_current_replay_checkpoint($1,'principal_token',$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_optional(&mut *tx)
    .await
    .expect("read current checkpoint");
    assert!(current.is_some(), "{role} should read a current checkpoint");

    sqlx::query("SAVEPOINT checkpoint_denied")
        .execute(&mut *tx)
        .await
        .expect("checkpoint savepoint");
    let checkpoint_error = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_record_replay_checkpoint($1,'principal_token',$2,$3)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(Uuid::new_v4())
    .fetch_one(&mut *tx)
    .await
    .expect_err("read-only role must not write a checkpoint");
    assert_eq!(database_code(&checkpoint_error).as_deref(), Some("42501"));
    sqlx::query("ROLLBACK TO SAVEPOINT checkpoint_denied")
        .execute(&mut *tx)
        .await
        .expect("restore after checkpoint denial");

    sqlx::query("SAVEPOINT repair_denied")
        .execute(&mut *tx)
        .await
        .expect("repair savepoint");
    let repair_error = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'principal_token',$2,$3)",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(Uuid::new_v4())
    .fetch_one(&mut *tx)
    .await
    .expect_err("read-only role must not repair a projection");
    assert_eq!(database_code(&repair_error).as_deref(), Some("42501"));
    sqlx::query("ROLLBACK TO SAVEPOINT repair_denied")
        .execute(&mut *tx)
        .await
        .expect("restore after repair denial");

    tx.rollback().await.expect("role rollback");
}

#[sqlx::test(migrations = "./migrations")]
async fn replay_checkpoint_and_repair_roles_are_explicit(pool: PgPool) {
    let (company_id, agent_id) = seed_company(&pool).await;
    let token_id = seed_token(&pool, company_id, agent_id).await;

    assert_admin_can_checkpoint_and_repair(&pool, company_id, token_id).await;
    assert_runtime_or_readonly_can_read_but_not_repair(
        &pool,
        "hsm_company_runtime",
        company_id,
        token_id,
    )
    .await;
    assert_runtime_or_readonly_can_read_but_not_repair(
        &pool,
        "hsm_company_readonly",
        company_id,
        token_id,
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn every_plpgsql_record_and_rebuild_api_requires_a_request_id(pool: PgPool) {
    // This is deliberately a catalog assertion rather than a list of typed
    // function names.  A newly added aggregate lane must adopt the same
    // immutable receipt boundary before it can expose a record/rebuild API.
    let missing_guards: Vec<String> = sqlx::query_scalar(
        "SELECT format('%s(%s)', proc.proname,
                       pg_get_function_identity_arguments(proc.oid))
           FROM pg_catalog.pg_proc AS proc
           JOIN pg_catalog.pg_namespace AS namespace
             ON namespace.oid = proc.pronamespace
           JOIN pg_catalog.pg_language AS language
             ON language.oid = proc.prolang
          WHERE namespace.nspname = 'public'
            AND proc.prokind = 'f'
            AND language.lanname = 'plpgsql'
            AND (proc.proname LIKE 'company_record_%'
                 OR proc.proname LIKE 'company_rebuild_%')
            AND 'p_request_id' = ANY(COALESCE(
                proc.proargnames, ARRAY[]::TEXT[]
            ))
            AND pg_get_functiondef(proc.oid) NOT LIKE '%p_request_id IS NULL%'
          ORDER BY proc.proname, pg_get_function_identity_arguments(proc.oid)",
    )
    .fetch_all(&pool)
    .await
    .expect("inspect checkpoint and repair function guards");
    assert!(
        missing_guards.is_empty(),
        "record/rebuild APIs without an entry request-id guard: {missing_guards:?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn typed_repair_apis_fail_before_replay_when_request_id_is_null(pool: PgPool) {
    let mut tx = pool.begin().await.expect("admin transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_admin'")
        .execute(&mut *tx)
        .await
        .expect("admin role");
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind("00000000-0000-0000-0000-000000000001")
        .execute(&mut *tx)
        .await
        .expect("tenant context");

    for (savepoint, statement) in [
        (
            "null_run_fork_repair",
            "SELECT company_rebuild_run_fork(
                '00000000-0000-0000-0000-000000000001'::uuid,
                '00000000-0000-0000-0000-000000000002'::uuid,
                NULL::uuid)",
        ),
        (
            "null_active_model_repair",
            "SELECT company_rebuild_active_model(
                '00000000-0000-0000-0000-000000000001'::uuid,
                NULL::uuid)",
        ),
        (
            "null_authority_checkpoint",
            "SELECT company_record_authority_replay_checkpoint(
                '00000000-0000-0000-0000-000000000001'::uuid,
                'principal_token',
                '00000000-0000-0000-0000-000000000002'::uuid,
                NULL::uuid)",
        ),
        (
            "null_generic_repair",
            "SELECT company_rebuild_projection(
                '00000000-0000-0000-0000-000000000001'::uuid,
                'run_fork',
                '00000000-0000-0000-0000-000000000002'::uuid,
                NULL::uuid)",
        ),
    ] {
        sqlx::query(&format!("SAVEPOINT {savepoint}"))
            .execute(&mut *tx)
            .await
            .expect("savepoint");
        let error = sqlx::query(statement)
            .execute(&mut *tx)
            .await
            .expect_err("null request id must fail closed");
        assert_eq!(
            database_code(&error).as_deref(),
            Some("23502"),
            "{statement}: {error}"
        );
        sqlx::query(&format!("ROLLBACK TO SAVEPOINT {savepoint}"))
            .execute(&mut *tx)
            .await
            .expect("rollback failed statement");
    }
    tx.rollback().await.expect("admin rollback");
}
