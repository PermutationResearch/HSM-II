//! The private tool-cycle checkpoint rows are immutable history.  The
//! sequence head is only an allocation cache and must be replayable and
//! repairable from that existing journal without exposing encrypted payloads.

use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn tool_cycle_head_history_replays_repairs_and_erases(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("tool-cycle-head-events-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Tool cycle head',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("task");
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("run");
    let session_id = "tool-cycle";
    let cycle_turn = 7_i64;

    let mut seed = pool.begin().await.expect("seed transaction");
    sqlx::query(
        "INSERT INTO company_tool_cycle_journal_heads(company_id,run_id,cycle_session_id,cycle_turn)
         VALUES($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .execute(&mut *seed)
    .await
    .expect("head baseline");
    for (sequence, digest) in [(0_i64, "0"), (1_i64, "1")] {
        sqlx::query(
            "INSERT INTO company_tool_cycle_checkpoints(
                company_id,run_id,task_id,cycle_session_id,cycle_turn,sequence,
                record_kind,record_digest,public_metadata,encrypted_record
             ) VALUES($1,$2,$3,$4,$5,$6,'user_turn',$7,$8,'enc:v2:test')",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(task_id)
        .bind(session_id)
        .bind(cycle_turn)
        .bind(sequence)
        .bind(format!("{digest:0>64}"))
        .bind(serde_json::json!({"kind":"user_turn","turn":cycle_turn}))
        .execute(&mut *seed)
        .await
        .expect("checkpoint");
        sqlx::query(
            "UPDATE company_tool_cycle_journal_heads SET next_sequence=$5
              WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(session_id)
        .bind(cycle_turn)
        .bind(sequence)
        .execute(&mut *seed)
        .await
        .expect("head allocation cursor");
    }
    seed.commit().await.expect("seed commit");

    let replay: (i64, i64, i64, bool, String) = sqlx::query_as(
        "SELECT checkpoint_count,last_sequence,next_sequence,has_drift,drift_kind
           FROM company_replay_tool_cycle_journal_head($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .fetch_one(&pool)
    .await
    .expect("replay head");
    assert_eq!(replay.0, 2);
    assert_eq!(replay.1, 1);
    assert_eq!(replay.2, 1);
    assert!(!replay.3);
    assert_eq!(replay.4, "in_sync");

    let mutation = sqlx::query(
        "UPDATE company_tool_cycle_journal_heads SET next_sequence=99
          WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .execute(&pool)
    .await
    .expect_err("tool-cycle head must match immutable checkpoint history");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("ALTER TABLE company_tool_cycle_journal_heads DISABLE TRIGGER company_tool_cycle_journal_heads_replay_guard")
        .execute(&pool)
        .await
        .expect("disable head trigger");
    sqlx::query(
        "UPDATE company_tool_cycle_journal_heads SET next_sequence=99
          WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .execute(&pool)
    .await
    .expect("forge head projection");
    sqlx::query("ALTER TABLE company_tool_cycle_journal_heads ENABLE TRIGGER company_tool_cycle_journal_heads_replay_guard")
        .execute(&pool)
        .await
        .expect("restore head trigger");

    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind
           FROM company_tool_cycle_journal_head_projection_drift($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .fetch_one(&pool)
    .await
    .expect("head drift");
    assert_eq!(drift, "snapshot_mismatch");

    let checkpoint_delete = sqlx::query(
        "DELETE FROM company_tool_cycle_checkpoints
          WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4 AND sequence=0",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .execute(&pool)
    .await
    .expect_err("checkpoint history must be append-only");
    assert_eq!(
        checkpoint_delete
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    let request_id = Uuid::new_v4();
    let repaired: serde_json::Value =
        sqlx::query_scalar("SELECT company_rebuild_tool_cycle_journal_head($1,$2,$3,$4,$5)")
            .bind(company_id)
            .bind(run_id)
            .bind(session_id)
            .bind(cycle_turn)
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("repair head");
    assert_eq!(repaired["idempotent"], false);
    let repeated: serde_json::Value =
        sqlx::query_scalar("SELECT company_rebuild_tool_cycle_journal_head($1,$2,$3,$4,$5)")
            .bind(company_id)
            .bind(run_id)
            .bind(session_id)
            .bind(cycle_turn)
            .bind(request_id)
            .fetch_one(&pool)
            .await
            .expect("idempotent repair head");
    assert_eq!(repeated["idempotent"], true);
    let repaired_sequence: i64 = sqlx::query_scalar(
        "SELECT next_sequence
           FROM company_tool_cycle_journal_heads
          WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=$4",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(session_id)
    .bind(cycle_turn)
    .fetch_one(&pool)
    .await
    .expect("repaired head");
    assert_eq!(repaired_sequence, 1);

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("tenant erasure");
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_tool_cycle_journal_head_repair_receipts WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("head repair receipt erasure");
    assert_eq!(remaining, 0);
}
