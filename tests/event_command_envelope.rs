//! Cross-ledger command identity for append-only event streams.
//!
//! Complete provenance is opt-in for new callers.  A command may append to
//! more than one aggregate ledger, but a retry key cannot be reused in a
//! different ledger and every participating event must carry the same causal
//! envelope.  Historical/partial provenance remains readable and writable at
//! the migration boundary.

use sqlx::PgPool;
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("command-envelope-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn set_company_context(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, company_id: Uuid) {
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind(company_id.to_string())
        .execute(&mut **tx)
        .await
        .expect("set tenant context");
}

async fn set_complete_event_context(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    causation_id: Uuid,
    correlation_id: Uuid,
    idempotency_key: &str,
) {
    for (setting, value) in [
        ("hsm.event_causation_id", causation_id.to_string()),
        ("hsm.event_correlation_id", correlation_id.to_string()),
        ("hsm.event_idempotency_key", idempotency_key.to_owned()),
    ] {
        sqlx::query("SELECT set_config($1,$2,true)")
            .bind(setting)
            .bind(value)
            .execute(&mut **tx)
            .await
            .expect("set event context");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn one_command_binds_multiple_ledgers_and_fences_cross_ledger_retry(pool: PgPool) {
    let company_id = seed_company(&pool, "multi-ledger").await;
    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();

    let mut command = pool.begin().await.expect("begin command");
    set_company_context(&mut command, company_id).await;
    set_complete_event_context(
        &mut command,
        causation_id,
        correlation_id,
        "cross-ledger-command-1",
    )
    .await;
    sqlx::query("INSERT INTO goals(company_id,title) VALUES($1,'goal')")
        .bind(company_id)
        .execute(&mut *command)
        .await
        .expect("append goal event");
    sqlx::query("INSERT INTO projects(company_id,title) VALUES($1,'project')")
        .bind(company_id)
        .execute(&mut *command)
        .await
        .expect("append project event in the same command");
    command.commit().await.expect("commit command");

    let envelope_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_event_command_envelopes
          WHERE company_id=$1 AND idempotency_key='cross-ledger-command-1'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read command envelope");
    assert_eq!(envelope_count, 1);

    let binding_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_event_command_bindings
          WHERE company_id=$1 AND idempotency_key='cross-ledger-command-1'",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read command bindings");
    assert_eq!(
        binding_count, 2,
        "goal and project ledgers share one command"
    );

    let envelope_mutation = sqlx::query(
        "UPDATE company_event_command_envelopes
            SET command_type='forged'
          WHERE company_id=$1 AND idempotency_key='cross-ledger-command-1'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("command reservations must be append-only");
    assert_eq!(database_code(&envelope_mutation).as_deref(), Some("23514"));

    let binding_mutation = sqlx::query(
        "UPDATE company_event_command_bindings
            SET event_type='forged'
          WHERE company_id=$1 AND idempotency_key='cross-ledger-command-1'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("command bindings must be append-only");
    assert_eq!(database_code(&binding_mutation).as_deref(), Some("23514"));

    let complete_provenance: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
             SELECT causation_id, correlation_id, idempotency_key
               FROM company_goal_events
              WHERE company_id=$1
             UNION ALL
             SELECT causation_id, correlation_id, idempotency_key
               FROM company_project_events
              WHERE company_id=$1
         ) event
          WHERE causation_id=$2 AND correlation_id=$3
            AND idempotency_key='cross-ledger-command-1'",
    )
    .bind(company_id)
    .bind(causation_id)
    .bind(correlation_id)
    .fetch_one(&pool)
    .await
    .expect("read bound event provenance");
    assert_eq!(complete_provenance, 2);

    // The project ledger has never claimed this key, so a per-ledger unique
    // index alone would allow this retry.  The cross-ledger reservation does
    // not: the command identity is already committed by the goal/project
    // command above.
    let mut retry = pool.begin().await.expect("begin retry");
    set_company_context(&mut retry, company_id).await;
    set_complete_event_context(
        &mut retry,
        causation_id,
        correlation_id,
        "cross-ledger-command-1",
    )
    .await;
    let error = sqlx::query("UPDATE projects SET title='retry' WHERE company_id=$1")
        .bind(company_id)
        .execute(&mut *retry)
        .await
        .expect_err("cross-ledger retry must fail closed");
    assert_eq!(database_code(&error).as_deref(), Some("23505"));
    retry.rollback().await.expect("rollback retry");

    let title: String = sqlx::query_scalar("SELECT title FROM projects WHERE company_id=$1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("read project after rejected retry");
    assert_eq!(title, "project");

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("tenant erasure cascades command ledgers");
    let residual_command_rows: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM company_event_command_envelopes WHERE company_id=$1)
              + (SELECT count(*) FROM company_event_command_bindings WHERE company_id=$1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read command ledgers after erasure");
    assert_eq!(residual_command_rows, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_command_can_append_multiple_run_lifecycle_rows_but_a_retry_is_fenced(pool: PgPool) {
    let company_id = seed_company(&pool, "multi-run-lifecycle").await;
    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();

    let mut command = pool.begin().await.expect("begin command");
    set_company_context(&mut command, company_id).await;
    set_complete_event_context(
        &mut command,
        causation_id,
        correlation_id,
        "run-admission-command-1",
    )
    .await;
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,status,external_system)
         VALUES($1,'running','command-envelope-test') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&mut *command)
    .await
    .expect("append run baseline");
    sqlx::query("UPDATE agent_runs SET summary='admitted' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(run_id)
        .execute(&mut *command)
        .await
        .expect("append admission lifecycle transition in the same command");
    command.commit().await.expect("commit command");

    let lifecycle_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_run_lifecycle_events
          WHERE company_id=$1 AND run_id=$2
            AND idempotency_key='run-admission-command-1'",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read lifecycle rows");
    assert_eq!(lifecycle_count, 2, "one command owns both lifecycle rows");

    let (envelope_count, binding_count): (i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT count(*) FROM company_event_command_envelopes
               WHERE company_id=$1 AND idempotency_key='run-admission-command-1'),
             (SELECT count(*) FROM company_event_command_bindings
               WHERE company_id=$1 AND event_table='company_run_lifecycle_events'
                 AND idempotency_key='run-admission-command-1')",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read command binding");
    assert_eq!(envelope_count, 1, "the command is reserved once");
    assert_eq!(binding_count, 2, "both lifecycle rows bind to that command");

    let mut retry = pool.begin().await.expect("begin retry");
    set_company_context(&mut retry, company_id).await;
    set_complete_event_context(
        &mut retry,
        causation_id,
        correlation_id,
        "run-admission-command-1",
    )
    .await;
    let error =
        sqlx::query("UPDATE agent_runs SET summary='replayed' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .execute(&mut *retry)
            .await
            .expect_err("a later transaction cannot reuse the command key");
    assert_eq!(database_code(&error).as_deref(), Some("23505"));
    retry.rollback().await.expect("rollback retry");

    let summary: Option<String> =
        sqlx::query_scalar("SELECT summary FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("read run after rejected retry");
    assert_eq!(summary.as_deref(), Some("admitted"));
}

#[sqlx::test(migrations = "./migrations")]
async fn command_context_cannot_change_identity_mid_transaction(pool: PgPool) {
    let company_id = seed_company(&pool, "identity-fence").await;
    let mut command = pool.begin().await.expect("begin command");
    set_company_context(&mut command, company_id).await;
    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();
    set_complete_event_context(
        &mut command,
        causation_id,
        correlation_id,
        "identity-fence-1",
    )
    .await;
    sqlx::query("INSERT INTO goals(company_id,title) VALUES($1,'goal')")
        .bind(company_id)
        .execute(&mut *command)
        .await
        .expect("append first event");

    // The command id is now transaction-local.  A caller that changes one
    // identity without starting a new command is rejected instead of letting
    // one retry key cover contradictory provenance.
    sqlx::query("SELECT set_config('hsm.event_causation_id',$1,true)")
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *command)
        .await
        .expect("change causal setting");
    let error = sqlx::query("INSERT INTO projects(company_id,title) VALUES($1,'project')")
        .bind(company_id)
        .execute(&mut *command)
        .await
        .expect_err("mismatched command identity must fail closed");
    assert_eq!(database_code(&error).as_deref(), Some("23514"));
    command
        .rollback()
        .await
        .expect("rollback mismatched command");

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_event_command_bindings WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read rolled-back command bindings");
    assert_eq!(
        event_count, 0,
        "the command reservation rolled back atomically"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn every_canonical_event_ledger_has_the_command_binding_trigger(pool: PgPool) {
    let expected_tables = [
        "company_task_state_events",
        "company_task_metadata_events",
        "company_goal_events",
        "company_project_events",
        "company_agent_events",
        "company_memory_entry_events",
        "company_memory_edge_events",
        "company_configuration_events",
        "company_run_lifecycle_events",
        "company_task_run_snapshot_events",
        "company_wait_condition_events",
        "company_workflow_frame_events",
        "company_run_fork_events",
        "company_run_fork_branch_events",
        "company_run_fork_branch_execution_intent_events",
        "company_active_model_events",
        "company_tool_execution_events",
        "company_automation_job_events",
        "company_runtime_daemon_events",
        "company_trigger_subscription_events",
        "company_review_annotation_events",
        "company_dri_assignment_events",
        "company_agent_squad_events",
        "company_agent_squad_member_events",
        "company_connector_session_events",
        "company_routine_events",
        "company_routine_run_events",
        "company_hitl_preference_events",
        "company_context_policy_events",
        "company_shared_thread_session_events",
        "company_agent_channel_membership_events",
        "company_task_operational_events",
        "company_task_context_events",
        "company_connector_account_events",
        "company_connector_oauth_state_events",
        "company_authority_events",
        "company_tool_catalog_events",
        "company_approval_request_events",
        "company_autonomy_policy_events",
        "company_gateway_policy_events",
        "company_external_record_events",
        "company_process_instance_events",
    ];
    let trigger_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger
          WHERE tgname='company_event_command_after_insert' AND NOT tgisinternal",
    )
    .fetch_one(&pool)
    .await
    .expect("read command trigger catalog");
    assert_eq!(trigger_count as usize, expected_tables.len());

    for table in expected_tables {
        let installed: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM pg_trigger trigger_row
                  JOIN pg_class relation ON relation.oid=trigger_row.tgrelid
                  JOIN pg_namespace namespace ON namespace.oid=relation.relnamespace
                 WHERE trigger_row.tgname='company_event_command_after_insert'
                   AND NOT trigger_row.tgisinternal
                   AND namespace.nspname='public' AND relation.relname=$1
             )",
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .expect("read command trigger");
        assert!(installed, "missing command trigger on {table}");
    }
}
