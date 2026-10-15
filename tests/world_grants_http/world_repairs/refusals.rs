//! Policy and identity denials must survive rollback as public boundary evidence.
use super::*;

async fn publication_fixture(f: &Fixture) -> (Uuid, Uuid, Value) {
    faulty_ratio(f).await;
    let workspace = enroll(f, true).await;
    f.ok(
        &f.caller_token,
        "calls",
        json!({"name":"ratio","args":[10,0,"refusal fixture"]}),
    )
    .await;
    let (status, intake) = executor(f, "repairs/intake", json!({"limit":100})).await;
    assert_eq!(status, StatusCode::OK, "{intake}");
    let id = Uuid::parse_str(intake["handled"][0]["episode_id"].as_str().unwrap()).unwrap();
    let (status, begun) = executor(
        f,
        &format!("repairs/{id}/publication/begin"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    (id, workspace, begun["publication"].clone())
}
async fn publish(f: &Fixture, id: Uuid, publication: &Value) -> Uuid {
    let (status, observed) = executor(f, &format!("repairs/{id}/publication/observe"), json!({"intent_id":publication["intent_id"],"lease_id":publication["lease_id"],"payload_sha256":publication["payload_sha256"],"external_ref":publication["external_ref"],"bead_id":"repair-refusal-test","status":"observed","error":null})).await;
    assert_eq!(status, StatusCode::OK, "{observed}");
    Uuid::parse_str(observed["repair"]["task_id"].as_str().unwrap()).unwrap()
}
async fn governance_receipt(f: &Fixture, id: Uuid, boundary: &str, reason: &str) {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_type='episode' AND subject_id=$3 AND payload->>'reason'=$4")
        .bind(f.company).bind(format!("{boundary}_refused")).bind(id.to_string()).bind(reason).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        count, 1,
        "{boundary}: durable governance receipt for {reason}"
    );
}
async fn task_receipt(f: &Fixture, task: Uuid, boundary: &str, reason: &str) {
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->'execution_intent'->>'boundary'=$3 AND payload->'detail'->>'code'=$4")
        .bind(f.company).bind(task).bind(boundary).bind(reason).fetch_one(&f.pool).await.unwrap();
    assert_eq!(count, 1, "{boundary}: durable task receipt for {reason}");
}

#[sqlx::test(migrations = "./migrations")]
async fn publication_begin_policy_refusal_has_governance_receipt(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    let (id, _, _) = publication_fixture(&f).await;
    let (status, refused) = executor(
        &f,
        &format!("repairs/{id}/publication/begin"),
        json!({"workspace_id":Uuid::new_v4(),"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "beads_not_enrolled");
    governance_receipt(
        &f,
        id,
        "world_repair_publication_begin",
        "beads_not_enrolled",
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn publication_observe_identity_refusal_has_governance_receipt(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    let (id, _, p) = publication_fixture(&f).await;
    let (status, refused) = executor(&f, &format!("repairs/{id}/publication/observe"), json!({"intent_id":p["intent_id"],"lease_id":Uuid::new_v4(),"payload_sha256":p["payload_sha256"],"external_ref":p["external_ref"],"bead_id":"repair-refusal-test","status":"observed","error":null})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "publication_identity_mismatch");
    governance_receipt(
        &f,
        id,
        "world_repair_publication_observe",
        "publication_identity_mismatch",
    )
    .await;
    // A refused observation must not publish a task or consume the original intent.
    publish(&f, id, &p).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn gate_get_verification_refusal_has_task_receipt(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    let (id, _, p) = publication_fixture(&f).await;
    let task = publish(&f, id, &p).await;
    let (status, refused) = executor_path(
        &f,
        "GET",
        &format!(
            "/api/company/companies/{}/world/repairs/{id}/gates",
            f.company
        ),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "verification_required");
    task_receipt(&f, task, "world_repair_gate_get", "verification_required").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn gate_observe_generation_refusal_has_task_receipt(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    let (id, _, p) = publication_fixture(&f).await;
    let task = publish(&f, id, &p).await;
    let (status, refused) = executor(&f, &format!("repairs/{id}/gates/observe"), json!({"generation":-1,"intent_id":Uuid::new_v4(),"lease_id":Uuid::new_v4(),"evidence_digest":"a".repeat(64),"status":"observed"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "gate_generation_stale");
    task_receipt(
        &f,
        task,
        "world_repair_gate_observe",
        "gate_generation_stale",
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn reconciliation_policy_refusal_has_task_receipt(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    let (id, _, p) = publication_fixture(&f).await;
    let task = publish(&f, id, &p).await;
    let (status, refused) = executor(
        &f,
        &format!("repairs/{id}/publication/reconcile"),
        json!({"workspace_id":Uuid::new_v4(),"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "beads_not_enrolled");
    task_receipt(&f, task, "world_repair_reconcile", "beads_not_enrolled").await;
}
