use super::*;
use sqlx::{postgres::PgPoolOptions, PgPool};
use uuid::Uuid;

struct ActiveLeaseFixture {
    company_id: Uuid,
    context: WorkerEnvironmentLeaseContext,
    _workspace: tempfile::TempDir,
}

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
        .expect("connect runtime-role pool")
}

async fn seed_active_lease_fixture(pool: &PgPool, slug: &str) -> ActiveLeaseFixture {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed lease-test company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) \
         VALUES($1,'worker lease test',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed lease-test task");
    let company_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) \
         VALUES($1,'lease-worker','operator','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed lease-test agent");
    let dispatch_generation = Uuid::new_v4();
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(
               company_id,task_id,company_agent_id,external_system,status,
               native_session_id,worker_lease_generation,
               worker_lease_expires_at,worker_lease_heartbeat_at,meta
           ) VALUES(
               $1,$2,$3,'hsm','running','lease-test-session',$4,
               clock_timestamp()+interval '1 hour',clock_timestamp(),
               jsonb_build_object('dispatch_generation',$4::text)
           ) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(company_agent_id)
    .bind(dispatch_generation)
    .fetch_one(pool)
    .await
    .expect("seed exact active run");

    let mut fixture_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .expect("begin lease fixture transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_migration_owner")
        .execute(&mut *fixture_tx)
        .await
        .expect("enter guarded lease fixture role");
    let lease_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_worker_environment_leases(
               company_id,company_agent_id,task_id,run_id,dispatch_generation,
               state,tool_allowlist_digest,policy_revision
           ) VALUES(
               $1,$2,$3,$4,$5,'active',
               'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
               'runtime-role-test-v1'
           ) RETURNING lease_id"#,
    )
    .bind(company_id)
    .bind(company_agent_id)
    .bind(task_id)
    .bind(run_id)
    .bind(dispatch_generation)
    .fetch_one(&mut *fixture_tx)
    .await
    .expect("seed active worker-environment lease");
    fixture_tx.commit().await.expect("commit lease fixture");

    let workspace = tempfile::tempdir().expect("create lease workspace");
    let workspace_root = workspace
        .path()
        .canonicalize()
        .expect("canonical lease workspace");
    let legacy_privileges: (bool, bool) = sqlx::query_as(
        "SELECT \
         has_table_privilege('hsm_company_runtime','public.agent_runs_stored','SELECT'), \
         has_table_privilege('hsm_company_runtime','public.agent_runs_stored','UPDATE')",
    )
    .fetch_one(pool)
    .await
    .expect("read untouched legacy runtime grants");
    assert_eq!(legacy_privileges, (true, true));
    // The legacy schema grants runtime SELECT/UPDATE on stored runs. Remove
    // those grants only in this isolated test database so the public lease
    // seam must use the narrow helpers rather than depend on broad access.
    sqlx::query("REVOKE SELECT, UPDATE ON public.agent_runs_stored FROM hsm_company_runtime")
        .execute(pool)
        .await
        .expect("restrict stored-run access in isolated lease fixture");
    let runtime_pool = runtime_role_pool(pool).await;
    ActiveLeaseFixture {
        company_id,
        context: WorkerEnvironmentLeaseContext {
            pool: runtime_pool,
            owner: LeaseOwner {
                company_id,
                company_agent_id,
                task_id,
                run_id,
                dispatch_generation,
                lease_id: Some(lease_id),
            },
            workspace_root,
        },
        _workspace: workspace,
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_validates_only_the_exact_active_run_fence(pool: PgPool) {
    let fixture = seed_active_lease_fixture(&pool, "runtime-lease-exact-fence").await;
    fixture
        .context
        .validate_active()
        .await
        .expect("exact active runtime fence");

    let changed_generation = Uuid::new_v4();
    sqlx::query(
        "UPDATE agent_runs SET meta=jsonb_set(meta,'{dispatch_generation}',to_jsonb($2::text),true) \
         WHERE company_id=$1 AND id=$3",
    )
    .bind(fixture.company_id)
    .bind(changed_generation)
    .bind(fixture.context.owner.run_id)
    .execute(&pool)
    .await
    .expect("change stored run generation");
    assert_eq!(
        fixture.context.validate_active().await.unwrap_err(),
        "worker environment lease is not active for this exact run"
    );

    sqlx::query(
        "UPDATE agent_runs SET meta=jsonb_set(meta,'{dispatch_generation}',to_jsonb($2::text),true) \
         WHERE company_id=$1 AND id=$3",
    )
    .bind(fixture.company_id)
    .bind(fixture.context.owner.dispatch_generation)
    .bind(fixture.context.owner.run_id)
    .execute(&pool)
    .await
    .expect("restore stored run generation");
    fixture
        .context
        .validate_active()
        .await
        .expect("restored exact runtime fence");

    sqlx::query(
        "UPDATE agent_runs SET status='error',finished_at=clock_timestamp() \
         WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(fixture.context.owner.run_id)
    .execute(&pool)
    .await
    .expect("settle stored run");
    assert_eq!(
        fixture.context.validate_active().await.unwrap_err(),
        "worker environment lease is not active for this exact run"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_reconciles_a_terminal_run_hidden_by_retention(pool: PgPool) {
    let fixture = seed_active_lease_fixture(&pool, "runtime-lease-retained-terminal").await;
    sqlx::query(
        "UPDATE agent_runs SET status='error',finished_at=clock_timestamp()-interval '2 days' \
         WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(fixture.context.owner.run_id)
    .execute(&pool)
    .await
    .expect("settle and age stored run");
    sqlx::query(
        r#"INSERT INTO company_retention_policies(
               company_id,policy_key,subject_type,retention_days,action
           ) VALUES($1,'worker-lease-terminal-retention','runs',1,'archive')"#,
    )
    .bind(fixture.company_id)
    .execute(&pool)
    .await
    .expect("install run presentation retention");

    let visible: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(fixture.company_id)
            .bind(fixture.context.owner.run_id)
            .fetch_one(&pool)
            .await
            .expect("read retention-filtered run view");
    assert_eq!(visible, 0, "fixture must be hidden by the public run view");

    assert_eq!(
        reconcile_pending_for_company(&fixture.context.pool, fixture.company_id, 10)
            .await
            .expect("runtime-role retained-run reconciliation"),
        1
    );
    let lease = status(&fixture.context.pool, &fixture.context.owner)
        .await
        .expect("read released lease")
        .expect("lease remains durable");
    assert_eq!(lease["state"], "released");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_has_only_tenant_checked_run_fence_helpers(pool: PgPool) {
    let fixture = seed_active_lease_fixture(&pool, "runtime-lease-helper-acl").await;
    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) \
         VALUES('runtime-lease-helper-foreign','runtime lease helper foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed foreign company");

    let privileges: (bool, bool, bool, bool, bool) = sqlx::query_as(
        r#"SELECT
             has_table_privilege('hsm_company_runtime','public.agent_runs_stored','SELECT'),
             has_table_privilege('hsm_company_runtime','public.agent_runs_stored','UPDATE'),
             has_function_privilege(
               'hsm_company_runtime',
               'public.company_worker_environment_run_fence_active(uuid,uuid,uuid,uuid,uuid)',
               'EXECUTE'),
             has_function_privilege(
               'hsm_company_runtime',
               'public.company_worker_environment_run_cleanup_required(uuid,uuid,uuid,uuid,uuid)',
               'EXECUTE'),
             has_function_privilege(
               'hsm_company_runtime',
               'public.company_worker_environment_lock_active_run(uuid,uuid,uuid,uuid,uuid)',
               'EXECUTE')"#,
    )
    .fetch_one(&pool)
    .await
    .expect("read runtime helper ACLs");
    assert_eq!(privileges, (false, false, true, true, false));

    let mut foreign_tx = company_os_core::database::begin_tenant_transaction(
        &fixture.context.pool,
        fixture.company_id,
    )
    .await
    .expect("begin runtime foreign-tenant probe");
    let error = sqlx::query_scalar::<_, bool>(
        "SELECT public.company_worker_environment_run_fence_active($1,$2,$3,$4,$5)",
    )
    .bind(foreign_company_id)
    .bind(Uuid::nil())
    .bind(Uuid::nil())
    .bind(Uuid::nil())
    .bind(Uuid::nil())
    .fetch_one(&mut *foreign_tx)
    .await
    .expect_err("foreign tenant must fail before run lookup");
    assert_eq!(
        error
            .as_database_error()
            .and_then(|database_error| database_error.code())
            .as_deref(),
        Some("42501")
    );
    foreign_tx.rollback().await.expect("rollback tenant probe");
}

#[test]
fn tool_allowlist_digest_is_order_independent_and_deduplicated() {
    assert_eq!(
        canonical_tool_allowlist_digest(&["calendar.create".into(), "crm.read".into()]),
        canonical_tool_allowlist_digest(&["crm.read".into(), "calendar.create".into()]),
    );
    assert_eq!(
        canonical_tool_allowlist_digest(&["crm.read".into(), "crm.read".into()]),
        canonical_tool_allowlist_digest(&["crm.read".into()]),
    );
}

#[test]
fn cleanup_pending_reconciliation_resumes_without_rebeginning_or_releasing_twice() {
    assert_eq!(
        cleanup_entry_for_state("cleanup_pending").expect("resume cleanup"),
        CleanupEntry::Resume
    );
    assert_eq!(
        cleanup_entry_for_state("released").expect("idempotent release"),
        CleanupEntry::Complete
    );
    assert_eq!(
        cleanup_entry_for_state("active").expect("fence active lease"),
        CleanupEntry::Begin
    );
}
