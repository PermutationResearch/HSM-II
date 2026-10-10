//! Root/DB integration coverage. These tests need the root harness and Postgres;
//! the small contract-crate tests are not a substitute for running this module.
use super::*;

fn captured_input() -> Value {
    let work = tempfile::tempdir().unwrap();
    let snapshot = work.path().join("knowledge.json");
    let context = work.path().join("context.md");
    let cli = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts/gestion-velora-knowledge.mjs");
    let capture = std::process::Command::new("node")
        .arg(&cli)
        .args(["freeze", "--out"])
        .arg(&snapshot)
        .output()
        .unwrap();
    assert!(
        capture.status.success(),
        "{}",
        String::from_utf8_lossy(&capture.stderr)
    );
    let receipt: Value = serde_json::from_slice(&capture.stdout).unwrap();
    let rendered = std::process::Command::new("node")
        .arg(&cli)
        .arg("render")
        .arg("--snapshot")
        .arg(&snapshot)
        .arg("--digest")
        .arg(receipt["snapshot_digest"].as_str().unwrap())
        .arg("--out")
        .arg(&context)
        .output()
        .unwrap();
    assert!(
        rendered.status.success(),
        "{}",
        String::from_utf8_lossy(&rendered.stderr)
    );
    let context_receipt: Value = serde_json::from_slice(&rendered.stdout).unwrap();
    json!({"snapshot_json":std::fs::read_to_string(snapshot).unwrap(),
        "snapshot_digest":receipt["snapshot_digest"],"context_digest":context_receipt["context_digest"]})
}

fn knowledge_envelope() -> NativeWorkerExecutionEnvelope {
    let mut envelope = test_native_worker_execution_envelope(
        "knowledge-worker",
        "coding_worker",
        super::super::super::worker_lane::WorkerLane::Full,
    );
    let knowledge = PreparedKnowledge::from_request(&captured_input()).unwrap();
    envelope.prompt_raw = knowledge.append_to_prompt(&envelope.prompt_raw);
    envelope.prompt_digest = format!(
        "sha256:{:x}",
        Sha256::digest(envelope.prompt_raw.as_bytes())
    );
    envelope.effective_prompt_receipt = Some(
        super::super::super::prompt_receipts::EffectivePromptReceipt::new(
            "native_worker",
            envelope.prompt_raw.as_bytes(),
            &[],
        )
        .unwrap(),
    );
    envelope.prepared_knowledge = Some(knowledge.bind_prompt(&envelope.prompt_raw).unwrap());
    envelope
}

#[test]
fn recovered_envelope_rejects_rehashed_false_knowledge_evidence() {
    let mut envelope = knowledge_envelope();
    let serialized = serde_json::to_value(&envelope).unwrap();
    let recovered: NativeWorkerExecutionEnvelope = serde_json::from_value(serialized).unwrap();
    recovered.validate(&envelope.digest().unwrap()).unwrap();
    assert_eq!(recovered, envelope);
    envelope.prepared_knowledge.as_mut().unwrap().start_byte += 1;
    assert!(envelope.validate(&envelope.digest().unwrap()).is_err());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn malformed_knowledge_refuses_dispatch_with_a_task_receipt(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "malformed-knowledge").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("knowledge-worker".into()),
            backend: Some("coding_worker".into()),
            prepared_knowledge: Some(json!({"snapshot_json":"not a snapshot"})),
            ..Default::default()
        },
    );
    let (status, Json(body)) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["component"], "prepared_knowledge");
    let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'",
    ).bind(company_id).bind(task_id).fetch_all(&pool).await.unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].0["detail"]["component"], "prepared_knowledge");
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(runs, 0, "refused knowledge must never dispatch");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unavailable_handbook_revision_refuses_dispatch_with_a_task_receipt(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "unavailable-handbook-revision").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let revision_id = Uuid::new_v4();
    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("knowledge-worker".into()),
            backend: Some("coding_worker".into()),
            prepared_knowledge: Some(json!({"handbook_revision_id": revision_id})),
            ..Default::default()
        },
    );
    let (status, Json(body)) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["component"], "prepared_knowledge");
    assert_eq!(
        body["message"],
        "requested handbook revision is unavailable or no longer current"
    );
    let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].0["detail"]["component"], "prepared_knowledge");
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(runs, 0, "unavailable knowledge must never dispatch");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn workflow_required_handbook_refuses_run_admission_without_approved_revision(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "required-handbook-knowledge").await;
    seed_human_owner(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) \
         VALUES($1,'qwen2.5:1.5b','test')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("adopt company model for handbook admission fixture");
    sqlx::query(
        "UPDATE tasks SET step_policy=jsonb_build_object('handbookKnowledge','required_current') \
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("owner".into()),
            backend: Some("coding_worker".into()),
            ..Default::default()
        },
    );
    let (status, Json(body)) = execute_worker_with_authority(&state, authority)
        .await
        .expect_err("a required handbook cannot be omitted");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "approved_handbook_required");
    assert_eq!(body["component"], "prepared_knowledge");
    let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].0["reason"], "approved_handbook_required");
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(runs, 0, "required knowledge must fail before run creation");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn lease_recovery_preserves_captured_knowledge_in_canonical_run(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "knowledge-recovery").await;
    let envelope = knowledge_envelope();
    let identity = NativeWorkerDispatchIdentity::new();
    let first = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        identity,
        "knowledge-worker",
        "coding_worker",
        super::super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
        None,
    )
    .await
    .unwrap();
    assert!(first.started());
    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(identity.run_id)
    .execute(&pool)
    .await
    .unwrap();
    let recovered = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "knowledge-worker",
        "coding_worker",
        super::super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
        None,
    )
    .await
    .unwrap();
    assert!(recovered.reclaimed());
    assert_eq!(recovered.identity().run_id, identity.run_id);
    assert_eq!(recovered.execution_envelope(), &envelope);
    let stored: SqlxJson<Value> =
        sqlx::query_scalar("SELECT meta->'execution_envelope' FROM agent_runs WHERE id=$1")
            .bind(identity.run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored.0, serde_json::to_value(envelope).unwrap());
}
