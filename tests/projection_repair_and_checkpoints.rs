//! Contract tests for the privileged projection/cache boundary.
//!
//! The test fixtures deliberately corrupt only the disposable projections by
//! disabling their normal triggers.  Canonical event rows must remain intact;
//! repair then restores the projection and records one append-only receipt.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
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
async fn goal_checkpoint_invalidates_on_new_history_and_repair_is_idempotent(pool: PgPool) {
    let company_id = seed_company(&pool, "repair-goal").await;
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title,description) VALUES($1,'canonical','desc') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create goal");
    sqlx::query("UPDATE goals SET title='canonical-v2' WHERE id=$1")
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("append goal history");

    let request_id = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'goal',$2,$3)")
            .bind(company_id)
            .bind(goal_id)
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("record goal checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let current: (Uuid, SqlxJson<Value>, i64, bool, Uuid) = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id \
         FROM company_current_replay_checkpoint($1,'goal',$2)",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("read current goal checkpoint");
    assert_eq!(current.1 .0["title"], "canonical-v2");
    assert_eq!(current.2, 2);
    assert!(!current.3);

    // Corrupt only the projection. The canonical event stream is untouched.
    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query("ALTER TABLE goals DISABLE TRIGGER company_goals_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable only goal event trigger");
    sqlx::query("UPDATE goals SET title='corrupt-cache' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt projection cache");
    sqlx::query("ALTER TABLE goals ENABLE TRIGGER company_goals_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore goal event trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit projection corruption");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'goal',$2,$3)")
            .bind(company_id)
            .bind(goal_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair goal projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let title: String = sqlx::query_scalar("SELECT title FROM goals WHERE id=$1")
        .bind(goal_id)
        .fetch_one(&pool)
        .await
        .expect("read repaired goal");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("count canonical goal events");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_projection_repair_receipts WHERE company_id=$1 AND aggregate_kind='goal' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("count goal repair receipts");
    assert_eq!(title, "canonical-v2");
    assert_eq!(
        event_count, 2,
        "repair must not append a synthetic goal event"
    );
    assert_eq!(receipt_count, 1);

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'goal',$2,$3)")
            .bind(company_id)
            .bind(goal_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("idempotent goal repair retry");
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE goals SET status='done' WHERE id=$1")
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("append post-checkpoint history");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id FROM company_current_replay_checkpoint($1,'goal',$2)",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_optional(&pool)
    .await
    .expect("read stale checkpoint");
    assert!(
        stale.is_none(),
        "a checkpoint behind the canonical head is unusable"
    );

    let checkpoint_update = sqlx::query(
        "UPDATE company_aggregate_replay_checkpoints SET deleted=true WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("checkpoint cache must be append-only");
    assert_eq!(database_code(&checkpoint_update).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn goal_repair_recreates_missing_projection_without_synthetic_baseline(pool: PgPool) {
    let company_id = seed_company(&pool, "repair-missing-goal").await;
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title,description) VALUES($1,'canonical','desc') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create goal");
    sqlx::query("UPDATE goals SET title='canonical-v2' WHERE id=$1")
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("append goal history");

    let mut corrupt_tx = pool.begin().await.expect("begin projection removal");
    sqlx::query("ALTER TABLE goals DISABLE TRIGGER company_goals_event_tombstone_before_delete")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable only goal tombstone trigger");
    sqlx::query("DELETE FROM goals WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(goal_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("remove projection cache");
    sqlx::query("ALTER TABLE goals ENABLE TRIGGER company_goals_event_tombstone_before_delete")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore goal tombstone trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit projection removal");

    sqlx::query_scalar::<_, SqlxJson<Value>>("SELECT company_rebuild_projection($1,'goal',$2,$3)")
        .bind(company_id)
        .bind(goal_id)
        .bind(Uuid::new_v4())
        .fetch_one(&pool)
        .await
        .expect("recreate goal projection");

    let title: String = sqlx::query_scalar("SELECT title FROM goals WHERE id=$1")
        .bind(goal_id)
        .fetch_one(&pool)
        .await
        .expect("read recreated goal");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_goal_events WHERE company_id=$1 AND goal_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("count canonical goal events");
    let drift_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_goal_projection_drift($1)")
            .bind(goal_id)
            .fetch_one(&pool)
            .await
            .expect("check recreated goal drift");

    assert_eq!(title, "canonical-v2");
    assert_eq!(event_count, 2, "repair must not append a new baseline");
    assert_eq!(drift_count, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn project_checkpoint_invalidates_and_repair_is_idempotent(pool: PgPool) {
    let company_id = seed_company(&pool, "repair-project").await;
    let project_id: Uuid = sqlx::query_scalar(
        "INSERT INTO projects(company_id,title,description,status,sort_order,kind) \
         VALUES($1,'canonical','desc','active',2,'work') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create project");
    sqlx::query(
        "UPDATE projects SET title='canonical-v2',status='paused',kind='personal' WHERE id=$1",
    )
    .bind(project_id)
    .execute(&pool)
    .await
    .expect("append project history");

    let request_id = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'project',$2,$3)")
            .bind(company_id)
            .bind(project_id)
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("record project checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);
    assert_eq!(checkpoint.0["snapshot"]["title"], "canonical-v2");
    assert_eq!(checkpoint.0["snapshot"]["kind"], "personal");

    let current: (Uuid, SqlxJson<Value>, i64, bool, Uuid) = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id \
         FROM company_current_replay_checkpoint($1,'project',$2)",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("read current project checkpoint");
    assert_eq!(current.1 .0["title"], "canonical-v2");
    assert_eq!(current.2, 2);
    assert!(!current.3);

    // Corrupt only the disposable projection. The canonical project history
    // and its checkpoint source event remain untouched.
    let mut corrupt_tx = pool.begin().await.expect("begin project cache corruption");
    sqlx::query("ALTER TABLE projects DISABLE TRIGGER company_projects_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable only project event trigger");
    sqlx::query("UPDATE projects SET title='corrupt-cache' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(project_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt project projection cache");
    sqlx::query("ALTER TABLE projects ENABLE TRIGGER company_projects_event_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore project event trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit project cache corruption");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'project',$2,$3)")
            .bind(company_id)
            .bind(project_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair project projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let projection: (String, String, String) =
        sqlx::query_as("SELECT title,status,kind FROM projects WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(project_id)
            .fetch_one(&pool)
            .await
            .expect("read repaired project");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_project_events WHERE company_id=$1 AND project_id=$2",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("count canonical project events");
    let receipt_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_projection_repair_receipts \
         WHERE company_id=$1 AND aggregate_kind='project' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("count project repair receipts");
    assert_eq!(
        projection,
        ("canonical-v2".into(), "paused".into(), "personal".into())
    );
    assert_eq!(
        event_count, 2,
        "repair must not append a synthetic project event"
    );
    assert_eq!(receipt_count, 1);

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'project',$2,$3)")
            .bind(company_id)
            .bind(project_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("idempotent project repair retry");
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE projects SET status='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(project_id)
        .execute(&pool)
        .await
        .expect("append post-checkpoint project history");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id FROM company_current_replay_checkpoint($1,'project',$2)",
    )
    .bind(company_id)
    .bind(project_id)
    .fetch_optional(&pool)
    .await
    .expect("read stale project checkpoint");
    assert!(
        stale.is_none(),
        "a checkpoint behind the project head is unusable"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn task_repairs_restore_state_metadata_and_dependencies_without_events(pool: PgPool) {
    let company_id = seed_company(&pool, "repair-task").await;
    let blocker_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'blocker',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create blocker task");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,specification,display_number) VALUES($1,'canonical','spec',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create canonical task");
    sqlx::query("UPDATE tasks SET state='blocked',title='canonical-v2' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("append task state and metadata history");
    sqlx::query(
        "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(blocker_id)
    .execute(&pool)
    .await
    .expect("append canonical dependency");

    let state_events_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_state_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count state history");
    let metadata_events_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count metadata history");

    let mut corrupt_tx = pool.begin().await.expect("begin task cache corruption");
    sqlx::query("ALTER TABLE tasks DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable task projection triggers");
    sqlx::query("ALTER TABLE task_dependencies DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable dependency projection triggers");
    sqlx::query("UPDATE tasks SET state='open',title='corrupt-cache' WHERE id=$1")
        .bind(task_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt task projection");
    sqlx::query("DELETE FROM task_dependencies WHERE company_id=$1 AND task_id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt dependency projection");
    sqlx::query("ALTER TABLE tasks ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore task projection triggers");
    sqlx::query("ALTER TABLE task_dependencies ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore dependency projection triggers");
    corrupt_tx
        .commit()
        .await
        .expect("commit task cache corruption");

    let state_repair: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'task_state',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair task state projection");
    assert_eq!(state_repair.0["aggregate_version"], 2);

    let metadata_repair: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'task_metadata',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair task metadata projection");
    assert_eq!(metadata_repair.0["aggregate_version"], 3);

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("read repaired task state");
    let title: String = sqlx::query_scalar("SELECT title FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("read repaired task metadata");
    let dependency_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_dependencies WHERE company_id=$1 AND task_id=$2 AND depends_on_task_id=$3",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(blocker_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired dependency");
    let state_events_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_state_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count state history after repair");
    let metadata_events_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_metadata_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count metadata history after repair");
    assert_eq!(state, "blocked");
    assert_eq!(title, "canonical-v2");
    assert_eq!(dependency_count, 1);
    assert_eq!(state_events_after, state_events_before);
    assert_eq!(metadata_events_after, metadata_events_before);
}

/// Batch 1 of the receipt-ledger consolidation (20261006040000): a repair
/// receipt is a governed ledger row, the old relation projects it unchanged,
/// and only the repair functions can write one.
#[sqlx::test(migrations = "./migrations")]
async fn repair_receipt_lands_in_governed_ledger_and_projects_back(pool: PgPool) {
    let company_id = seed_company(&pool, "repair-ledger").await;
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title,description) VALUES($1,'canonical','desc') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create goal");
    sqlx::query("UPDATE goals SET title='canonical-v2' WHERE id=$1")
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("append goal history");

    let request_id = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'goal',$2,$3)")
            .bind(company_id)
            .bind(goal_id)
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("repair goal projection");
    let receipt_id: Uuid = repaired.0["receipt_id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("repair returns its receipt id");

    let ledger: (String, String, String, String, String, String, SqlxJson<Value>) =
        sqlx::query_as(
            "SELECT family,action,origin,actor,subject_type,subject_id,payload \
             FROM governance_events_stored WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(receipt_id)
        .fetch_one(&pool)
        .await
        .expect("the repair receipt is a governed ledger row");
    assert_eq!(ledger.0, "projection_repair");
    assert_eq!(ledger.1, "projection_repair_receipt");
    assert_eq!(ledger.2, "system");
    assert_eq!(ledger.3, ledger.6 .0["created_by"].as_str().unwrap());
    assert_eq!(ledger.4, "goal");
    assert_eq!(ledger.5, goal_id.to_string());
    assert_eq!(ledger.6 .0["request_id"], request_id.to_string());
    assert_eq!(ledger.6 .0["aggregate_version"], 2);
    assert_eq!(
        ledger.6 .0["schema"],
        "company-os.projection-repair-receipt/v1"
    );

    let projected: (Uuid, String, Uuid, i64, Uuid, bool, SqlxJson<Value>) = sqlx::query_as(
        "SELECT id,aggregate_kind,aggregate_id,aggregate_version,request_id,deleted,result \
         FROM company_projection_repair_receipts WHERE company_id=$1 AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(goal_id)
    .fetch_one(&pool)
    .await
    .expect("the old relation projects the ledger row");
    assert_eq!(projected.0, receipt_id);
    assert_eq!(projected.1, "goal");
    assert_eq!(projected.2, goal_id);
    assert_eq!(projected.3, 2);
    assert_eq!(projected.4, request_id);
    assert!(!projected.5);
    assert_eq!(projected.6 .0, ledger.6 .0["result"]);

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'goal',$2,$3)")
            .bind(company_id)
            .bind(goal_id)
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("idempotent retry");
    assert_eq!(retry.0["idempotent"], true);
    assert_eq!(retry.0["receipt_id"], receipt_id.to_string());

    let duplicate = sqlx::query(
        "INSERT INTO company_projection_repair_receipts \
         (company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,request_id,deleted,result,created_by) \
         SELECT company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,request_id,deleted,result,created_by \
           FROM company_projection_repair_receipts WHERE id=$1",
    )
    .bind(receipt_id)
    .execute(&pool)
    .await
    .expect_err("one receipt per repair request");
    assert_eq!(database_code(&duplicate).as_deref(), Some("23505"));

    let rewrite = sqlx::query("UPDATE governance_events_stored SET payload='{}' WHERE id=$1")
        .bind(receipt_id)
        .execute(&pool)
        .await
        .expect_err("ledger receipts are append-only");
    assert!(rewrite.to_string().contains("append-only"), "{rewrite}");

    let mut runtime = pool.begin().await.expect("runtime transaction");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *runtime)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *runtime)
        .await
        .expect("tenant context");
    let forged = sqlx::query(
        "INSERT INTO governance_events \
         (company_id,actor,action,subject_type,subject_id,payload,origin,family) \
         VALUES($1,'runtime','projection_repair_receipt','goal',$2,$3,'system','projection_repair')",
    )
    .bind(company_id)
    .bind(goal_id.to_string())
    .bind(SqlxJson(serde_json::json!({
        "schema": "company-os.projection-repair-receipt/v1",
        "aggregate_kind": "goal",
        "aggregate_id": goal_id,
        "aggregate_version": 2,
        "source_event_id": Uuid::new_v4(),
        "request_id": Uuid::new_v4(),
        "deleted": false,
        "result": {},
        "created_by": "runtime",
    })))
    .execute(&mut *runtime)
    .await
    .expect_err("the runtime cannot forge a repair receipt");
    assert_eq!(database_code(&forged).as_deref(), Some("42501"));
    assert!(forged.to_string().contains("written only by the repair functions"));
}
