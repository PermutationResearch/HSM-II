//! Focused contract tests for replayable workflow-frame projections and
//! explicit cross-run successor lineage.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_frame_scope(pool: &PgPool, label: &str) -> (Uuid, Uuid, Uuid, Uuid, String) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(format!("workflow-frame-{label}-{}", Uuid::new_v4()))
            .bind("Workflow frame event sourcing")
            .fetch_one(pool)
            .await
            .expect("seed company");
    let definition_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_workflow_definitions(company_id,slug,created_by) VALUES($1,$2,'test') RETURNING id",
    )
    .bind(company_id)
    .bind(format!("frame-{label}-{}", Uuid::new_v4().simple()))
    .fetch_one(pool)
    .await
    .expect("seed workflow definition");
    let definition_hash = format!("sha256:{}", "a".repeat(64));
    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_definition_versions(
               company_id,definition_id,version,source_text,source_hash,
               definition_hash,compiled_ir,created_by)
           VALUES($1,$2,1,'source',$3,$4,$5,'test') RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(format!("sha256:{}", "b".repeat(64)))
    .bind(&definition_hash)
    .bind(SqlxJson(serde_json::json!({
        "schema": "hsm.company_os.workflow_definition.v2"
    })))
    .fetch_one(pool)
    .await
    .expect("seed workflow definition version");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Frame task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed frame task");
    (
        company_id,
        definition_id,
        version_id,
        task_id,
        definition_hash,
    )
}

async fn seed_run(pool: &PgPool, company_id: Uuid, task_id: Uuid, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system,finished_at) \
         VALUES($1,$2,$3,'hsm',CASE WHEN $3='success' THEN clock_timestamp() ELSE NULL END) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(status)
    .fetch_one(pool)
    .await
    .expect("seed run")
}

async fn seed_frame(
    pool: &PgPool,
    company_id: Uuid,
    definition_id: Uuid,
    version_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    definition_hash: &str,
    attempt: i32,
    status: &str,
    start_event_seq: Option<i64>,
    end_event_seq: Option<i64>,
) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_workflow_frames(
               company_id,workflow_run_id,workflow_task_id,workflow_definition_id,
               workflow_definition_version_id,definition_version,definition_hash,
               node_id,node_kind,node_order,attempt,status,start_event_seq,end_event_seq,
               finished_at)
           VALUES($1,$2,$3,$4,$5,1,$6,'implement','task',0,$7,$8,$9,$10,
                  CASE WHEN $8 IN ('succeeded','failed','cancelled','skipped','interrupted')
                       THEN clock_timestamp() ELSE NULL END)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .bind(definition_id)
    .bind(version_id)
    .bind(definition_hash)
    .bind(attempt)
    .bind(status)
    .bind(start_event_seq)
    .bind(end_event_seq)
    .fetch_one(pool)
    .await
    .expect("seed workflow frame")
}

#[sqlx::test(migrations = "./migrations")]
async fn workflow_frame_history_replays_repairs_and_erases_with_tenant(pool: PgPool) {
    let (company_id, definition_id, version_id, task_id, definition_hash) =
        seed_frame_scope(&pool, "replay").await;
    let run_id = seed_run(&pool, company_id, task_id, "running").await;
    let frame_id = seed_frame(
        &pool,
        company_id,
        definition_id,
        version_id,
        task_id,
        run_id,
        &definition_hash,
        1,
        "queued",
        Some(1),
        None,
    )
    .await;

    sqlx::query(
        "UPDATE company_workflow_frames SET status='running' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .execute(&pool)
    .await
    .expect("append frame transition");
    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_frame_events WHERE company_id=$1 AND frame_id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("count frame history");
    assert_eq!(event_count, 2);

    // Provenance settings are applied by the event envelope trigger, not
    // trusted only to whichever projection writer happened to append it.
    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();
    let mut provenance_tx = pool.begin().await.expect("begin provenance transaction");
    sqlx::query("SELECT set_config('hsm.event_causation_id',$1,true)")
        .bind(causation_id.to_string())
        .execute(&mut *provenance_tx)
        .await
        .expect("set causation context");
    sqlx::query("SELECT set_config('hsm.event_correlation_id',$1,true)")
        .bind(correlation_id.to_string())
        .execute(&mut *provenance_tx)
        .await
        .expect("set correlation context");
    sqlx::query(
        "UPDATE company_workflow_frames SET status='waiting' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .execute(&mut *provenance_tx)
    .await
    .expect("append provenance frame transition");
    provenance_tx
        .commit()
        .await
        .expect("commit provenance transaction");
    let envelope: (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT causation_id,correlation_id FROM company_workflow_frame_events
          WHERE company_id=$1 AND frame_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("read frame event envelope");
    assert_eq!(envelope, (Some(causation_id), Some(correlation_id)));

    // A canonical append whose snapshot names another frame must fail before
    // it can poison replay.  The old projection-only checks caught this only
    // when the stream was replayed.
    let forged_snapshot = serde_json::json!({
        "id": Uuid::new_v4(),
        "company_id": company_id,
        "status": "running"
    });
    let identity_error = sqlx::query(
        "INSERT INTO company_workflow_frame_events(
             company_id,frame_id,aggregate_version,event_type,schema_version,
             from_status,to_status,snapshot,actor
         ) VALUES($1,$2,4,'workflow_frame_changed.v1',1,'waiting','running',$3,'test')",
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(SqlxJson(forged_snapshot))
    .execute(&pool)
    .await
    .expect_err("workflow-frame event identity must be immutable");
    assert_eq!(
        identity_error
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    let exported_head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'workflow_frame',$2)")
            .bind(company_id)
            .bind(frame_id)
            .fetch_one(&pool)
            .await
            .expect("export workflow frame stream head");
    assert_eq!(exported_head.0["aggregate_kind"], "workflow_frame");
    assert_eq!(exported_head.0["aggregate_version"], 3);

    let replay: (SqlxJson<Value>, String, i64, bool) = sqlx::query_as(
        "SELECT snapshot,status,aggregate_version,deleted FROM company_replay_workflow_frame($1,$2)",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("replay workflow frame");
    assert_eq!(replay.1, "waiting");
    assert_eq!(replay.2, 3);
    assert!(!replay.3);
    assert_eq!(replay.0 .0["status"], "waiting");

    let mutation = sqlx::query(
        "UPDATE company_workflow_frame_events SET to_status='queued' \
         WHERE company_id=$1 AND frame_id=$2 AND aggregate_version=2",
    )
    .bind(company_id)
    .bind(frame_id)
    .execute(&pool)
    .await
    .expect_err("frame event history must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("ALTER TABLE company_workflow_frames DISABLE TRIGGER company_workflow_frames_event_after_update")
        .execute(&pool)
        .await
        .expect("disable frame event trigger for drift fixture");
    sqlx::query(
        "UPDATE company_workflow_frames SET status='settlement_pending' WHERE company_id=$1 AND id=$2",
    )
        .bind(company_id)
        .bind(frame_id)
        .execute(&pool)
        .await
        .expect("forge frame projection drift");
    sqlx::query("ALTER TABLE company_workflow_frames ENABLE TRIGGER company_workflow_frames_event_after_update")
        .execute(&pool)
        .await
        .expect("restore frame event trigger");
    let issue: String = sqlx::query_scalar(
        "SELECT issue FROM company_workflow_frame_projection_drift($1) WHERE frame_id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("read frame drift");
    assert_eq!(issue, "projection_mismatch");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_workflow_frame($1,$2,$3)")
            .bind(company_id)
            .bind(frame_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair frame projection");
    assert_eq!(repaired.0["idempotent"], false);
    let repaired_status: String = sqlx::query_scalar(
        "SELECT status FROM company_workflow_frames WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired frame");
    assert_eq!(repaired_status, "waiting");

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_workflow_frame_replay_checkpoint($1,$2,$3)")
            .bind(company_id)
            .bind(frame_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("record frame replay checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 3);

    let generic_checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'workflow_frame',$2,$3)")
            .bind(company_id)
            .bind(frame_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("generic frame checkpoint");
    assert_eq!(generic_checkpoint.0["aggregate_version"], 3);
    let generic_current: (Uuid, SqlxJson<Value>, i64, bool, Uuid) = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id
           FROM company_current_replay_checkpoint($1,'workflow_frame',$2)",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("generic current frame checkpoint");
    assert_eq!(generic_current.2, 3);
    assert!(!generic_current.3);
    assert_eq!(generic_current.1 .0["status"], "waiting");
    let generic_repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'workflow_frame',$2,$3)")
            .bind(company_id)
            .bind(frame_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("generic frame projection repair");
    assert_eq!(generic_repaired.0["idempotent"], false);

    let drift_after_repair: String = sqlx::query_scalar(
        "SELECT issue FROM company_workflow_frame_projection_drift($1) WHERE frame_id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_one(&pool)
    .await
    .expect("read clean frame drift");
    assert_eq!(drift_after_repair, "clean");

    sqlx::query(
        "UPDATE company_workflow_frames SET status='running' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(frame_id)
    .execute(&pool)
    .await
    .expect("append post-checkpoint frame history");
    let stale_checkpoint: Option<Uuid> = sqlx::query_scalar(
        "SELECT checkpoint_id FROM company_current_workflow_frame_replay_checkpoint($1,$2)",
    )
    .bind(company_id)
    .bind(frame_id)
    .fetch_optional(&pool)
    .await
    .expect("read current frame replay checkpoint");
    assert!(
        stale_checkpoint.is_none(),
        "stale frame checkpoints are unusable"
    );

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company erasure");
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_workflow_frame_events WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count erased frame history");
    assert_eq!(remaining, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn workflow_frame_successor_binding_is_exact_and_idempotent(pool: PgPool) {
    let (company_id, definition_id, version_id, task_id, definition_hash) =
        seed_frame_scope(&pool, "successor").await;
    let source_run = seed_run(&pool, company_id, task_id, "success").await;
    let successor_run = seed_run(&pool, company_id, task_id, "running").await;
    let source_frame = seed_frame(
        &pool,
        company_id,
        definition_id,
        version_id,
        task_id,
        source_run,
        &definition_hash,
        1,
        "succeeded",
        Some(1),
        Some(2),
    )
    .await;
    let successor_frame = seed_frame(
        &pool,
        company_id,
        definition_id,
        version_id,
        task_id,
        successor_run,
        &definition_hash,
        2,
        "queued",
        Some(1),
        None,
    )
    .await;
    let snapshot_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_snapshots(
               company_id,task_id,run_id,workflow,source_system,version,hash)
           VALUES($1,$2,$3,'workflow-frame','test',1,$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(source_run)
    .bind("d".repeat(64))
    .fetch_one(&pool)
    .await
    .expect("seed snapshot artifact");
    let checkpoint_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_workflow_frame_checkpoints(
               company_id,workflow_run_id,frame_id,snapshot_artifact_id,
               definition_hash,created_by)
           VALUES($1,$2,$3,$4,$5,'test') RETURNING id"#,
    )
    .bind(company_id)
    .bind(source_run)
    .bind(source_frame)
    .bind(snapshot_id)
    .bind(&definition_hash)
    .fetch_one(&pool)
    .await
    .expect("seed terminal frame checkpoint");

    let mut tx = pool
        .begin()
        .await
        .expect("begin successor binding transaction");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("set tenant context");
    let first: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_bind_successor($1,$2,$3,$4,$5,$6,'operator')",
    )
    .bind(company_id)
    .bind(source_frame)
    .bind(successor_frame)
    .bind(checkpoint_id)
    .bind(2_i64)
    .bind(1_i64)
    .fetch_one(&mut *tx)
    .await
    .expect("bind successor frame");
    assert_eq!(first.0["created"], true);
    let second: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_workflow_frame_bind_successor($1,$2,$3,$4,$5,$6,'operator')",
    )
    .bind(company_id)
    .bind(source_frame)
    .bind(successor_frame)
    .bind(checkpoint_id)
    .bind(2_i64)
    .bind(1_i64)
    .fetch_one(&mut *tx)
    .await
    .expect("retry successor frame binding");
    assert_eq!(second.0["created"], false);

    let bad =
        sqlx::query("SELECT company_workflow_frame_bind_successor($1,$2,$3,$4,$5,$6,'operator')")
            .bind(company_id)
            .bind(source_frame)
            .bind(successor_frame)
            .bind(checkpoint_id)
            .bind(3_i64)
            .bind(1_i64)
            .execute(&mut *tx)
            .await
            .expect_err("successor binding must reject changed source evidence");
    assert_eq!(
        bad.as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );
    tx.commit()
        .await
        .expect("commit successor binding transaction");
}
