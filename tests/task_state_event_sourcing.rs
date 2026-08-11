//! Contract tests for the task-state event-sourcing migration boundary.
//!
//! Existing task rows become projections at a declared baseline. Every task
//! created after that boundary must start with an immutable version-1 event so
//! replay never has to infer an initial state from the projection it verifies.

use sqlx::PgPool;
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn task_creation_appends_version_one_state_baseline(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-baseline").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'baseline task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    let event: (i64, String, i16, Option<String>, Option<String>) = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,schema_version,from_state,to_state
           FROM company_task_state_events
           WHERE company_id=$1 AND task_id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load canonical task-state baseline");

    assert_eq!(
        event,
        (
            1,
            "task_state_baseline.v1".to_string(),
            1,
            None,
            Some("open".to_string()),
        )
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn task_state_update_appends_next_version_before_projection_change(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-transition").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'transition task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    sqlx::query("UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("change task projection state");

    let events: Vec<(i64, String, Option<String>, Option<String>)> = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,from_state,to_state
           FROM company_task_state_events
           WHERE company_id=$1 AND task_id=$2
           ORDER BY aggregate_version"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_all(&pool)
    .await
    .expect("load canonical task-state history");

    assert_eq!(
        events,
        vec![
            (
                1,
                "task_state_baseline.v1".to_string(),
                None,
                Some("open".to_string()),
            ),
            (
                2,
                "task_state_changed.v1".to_string(),
                Some("open".to_string()),
                Some("blocked".to_string()),
            ),
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn ledger_append_failure_rolls_back_task_state_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-append-rollback").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'rollback task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_task_state_change_event()
           RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN
               IF NEW.event_type = 'task_state_changed.v1' THEN
                   RAISE EXCEPTION 'forced canonical event failure';
               END IF;
               RETURN NEW;
           END
           $$;
           CREATE TRIGGER reject_task_state_change_event
               BEFORE INSERT ON company_task_state_events
               FOR EACH ROW EXECUTE FUNCTION reject_task_state_change_event();"#,
    )
    .execute(&pool)
    .await
    .expect("install event failure injection");

    let update = sqlx::query("UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await;
    assert!(
        update.is_err(),
        "projection update must fail when canonical append fails"
    );

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task projection after failed append");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_state_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count canonical events after failed append");

    assert_eq!(state, "open");
    assert_eq!(event_count, 1, "only the baseline may survive");
}

#[sqlx::test(migrations = "./migrations")]
async fn predecessor_state_mismatch_refuses_projection_update(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-predecessor-mismatch").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'drift task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    // Simulate owner-level corruption or a broken future writer: the ledger
    // claims version 2 reached `done`, while the mutable projection remains
    // `open`. The next ordinary projection update must fail closed rather than
    // extending two contradictory histories.
    sqlx::query(
        r#"INSERT INTO company_task_state_events(
               company_id,task_id,aggregate_version,event_type,schema_version,
               from_state,to_state,actor
           ) VALUES($1,$2,2,'task_state_changed.v1',1,'open','done','forged-owner')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("forge divergent owner-level event");

    let update = sqlx::query("UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await;
    let error = update.expect_err("projection drift must refuse a new transition");
    let code = database_code(&error);
    assert_eq!(code.as_deref(), Some("23514"));

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load refused task projection");
    assert_eq!(state, "open");
}

#[sqlx::test(migrations = "./migrations")]
async fn replay_is_deterministic_for_a_valid_task_state_history(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-replay").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'replay task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");
    sqlx::query("UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("append state transition");

    let replay = || {
        sqlx::query_as::<_, (Option<String>, i64, bool)>(
            "SELECT state,aggregate_version,deleted \
             FROM company_replay_task_state($1,$2)",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
    };
    let first = replay().await.expect("first deterministic replay");
    let second = replay().await.expect("second deterministic replay");

    assert_eq!(first, (Some("blocked".to_string()), 2, false));
    assert_eq!(second, first);
}

#[sqlx::test(migrations = "./migrations")]
async fn projection_status_reports_clean_and_divergent_state(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-drift-status").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'drift status task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");
    sqlx::query("UPDATE tasks SET state='blocked' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("append state transition");

    let load_status = || {
        sqlx::query_as::<_, (Option<String>, Option<String>, i64, bool, String)>(
            r#"SELECT projected_state,replayed_state,aggregate_version,has_drift,drift_kind
               FROM company_task_state_projection_drift($1)
               WHERE task_id=$2"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
    };
    let clean = load_status().await.expect("load clean projection status");
    assert_eq!(
        clean,
        (
            Some("blocked".to_string()),
            Some("blocked".to_string()),
            2,
            false,
            "in_sync".to_string(),
        )
    );

    sqlx::query(
        r#"INSERT INTO company_task_state_events(
               company_id,task_id,aggregate_version,event_type,schema_version,
               from_state,to_state,actor
           ) VALUES($1,$2,3,'task_state_changed.v1',1,'blocked','done','forged-owner')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("forge owner-level projection drift");

    let drift = load_status()
        .await
        .expect("load divergent projection status");
    assert_eq!(
        drift,
        (
            Some("blocked".to_string()),
            Some("done".to_string()),
            3,
            true,
            "state_mismatch".to_string(),
        )
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn task_deletion_appends_terminal_tombstone(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-tombstone").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'deleted task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    sqlx::query("DELETE FROM tasks WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("delete task projection");

    let tombstone: (i64, String, Option<String>, Option<String>) = sqlx::query_as(
        r#"SELECT aggregate_version,event_type,from_state,to_state
           FROM company_task_state_events
           WHERE company_id=$1 AND task_id=$2
           ORDER BY aggregate_version DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load deletion tombstone");
    assert_eq!(
        tombstone,
        (
            2,
            "task_deleted.v1".to_string(),
            Some("open".to_string()),
            None,
        )
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn task_state_history_refuses_rewrite_but_allows_company_erasure(pool: PgPool) {
    let company_id = seed_company(&pool, "task-state-append-only").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'immutable task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    let update = sqlx::query(
        "UPDATE company_task_state_events SET actor='forged' \
         WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("canonical history must refuse UPDATE");
    assert_eq!(database_code(&update).as_deref(), Some("23514"));

    let delete =
        sqlx::query("DELETE FROM company_task_state_events WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .expect_err("canonical history must refuse direct DELETE");
    assert_eq!(database_code(&delete).as_deref(), Some("23514"));

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company erasure must cascade through canonical history");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_task_state_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count history after company erasure");
    assert_eq!(remaining, 0);
}
