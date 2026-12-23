//! Real PostgreSQL and public router sequences; no provider or test-only executor bypass.
use super::*;

#[path = "world_repairs/claim_faults.rs"]
mod claim_faults;
#[path = "world_repairs/refusals.rs"]
mod refusals;

const EXECUTOR: &str = "world-repair-public-http-executor";
struct ExecutorEnvironment(Vec<(&'static str, Option<String>)>);
impl ExecutorEnvironment {
    fn new(company: Uuid) -> Self {
        let names = [
            "HSM_BEADS_OUTBOX_EXECUTOR_TOKEN",
            "HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID",
        ];
        let previous = names
            .iter()
            .map(|name| (*name, std::env::var(name).ok()))
            .collect();
        std::env::set_var(names[0], EXECUTOR);
        std::env::set_var(names[1], company.to_string());
        Self(previous)
    }
}
impl Drop for ExecutorEnvironment {
    fn drop(&mut self) {
        for (name, previous) in &self.0 {
            match previous {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}
async fn executor(f: &Fixture, suffix: &str, body: Value) -> (StatusCode, Value) {
    executor_path(
        f,
        "POST",
        &format!("/api/company/companies/{}/world/{suffix}", f.company),
        body,
    )
    .await
}
async fn executor_path(f: &Fixture, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    executor_path_as(f, &f.agent_token, method, path, body).await
}
async fn executor_path_as(
    f: &Fixture,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = f
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {BEARER}"))
                .header("x-hsm-principal-token", token)
                .header("x-hsm-principal-company-id", f.company.to_string())
                .header("x-hsm-beads-outbox-executor", EXECUTOR)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn get(f: &Fixture, token: &str, suffix: &str) -> (StatusCode, Value) {
    f.request_method(
        "GET",
        token,
        &format!("/api/company/companies/{}/world/{suffix}", f.company),
        Value::Null,
    )
    .await
}
async fn faulty_ratio(f: &Fixture) -> Uuid {
    let proposal = f
        .ok(
            &f.agent_token,
            "definitions",
            json!({
                "source":"(defn ratio [a b context] (/ a b))",
                "examples":[{"args":[10,2,"example"],"expect":5}]
            }),
        )
        .await;
    let version = proposal["version"]["id"].as_str().unwrap();
    f.ok(
        &f.owner_token,
        &format!("definitions/{version}/decision"),
        json!({"decision":"accept"}),
    )
    .await;
    Uuid::parse_str(version).unwrap()
}
async fn enroll(f: &Fixture, publish: bool) -> Uuid {
    let workspace = Uuid::new_v4();
    f.ok(&f.owner_token, "repair-enrollment", json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observe":true,"publish":publish,"unattended":false})).await;
    workspace
}

#[sqlx::test(migrations = "./migrations")]
async fn world_repair_failure_intake_deduplicates_and_preserves_large_private_context(
    pool: PgPool,
) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    let failed_version = faulty_ratio(&f).await;
    enroll(&f, false).await;
    let private = "private-input-".repeat(1_000);
    let mut events = Vec::new();
    for _ in 0..2 {
        let response = f
            .ok(
                &f.caller_token,
                "calls",
                json!({"name":"ratio","args":[10,0,private]}),
            )
            .await;
        assert_eq!(response["outcome"]["ok"], false);
        events.push(response["event_id"].clone());
    }
    let (first, second) = tokio::join!(
        executor(&f, "repairs/intake", json!({"limit":100})),
        executor(&f, "repairs/intake", json!({"limit":100}))
    );
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(second.0, StatusCode::OK, "{}", second.1);
    assert_eq!(
        executor(&f, "repairs/intake", json!({"limit":100})).await.1["handled"],
        json!([])
    );
    let (status, listed) = get(&f, &f.owner_token, "repairs").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["repairs"].as_array().unwrap().len(), 1);
    let repair = &listed["repairs"][0];
    assert_eq!(repair["occurrence_count"], 2);
    assert_eq!(repair["generation"], 2);
    assert_eq!(repair["failed_version_id"], json!(failed_version));
    assert_eq!(repair["stage"], "queued");
    assert!(!listed.to_string().contains("private-input"));
    let id = repair["id"].as_str().unwrap();
    let (status, detail) = get(&f, &f.owner_token, &format!("repairs/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["occurrences"].as_array().unwrap().len(), 2);
    let (status, context) = get(&f, &f.owner_token, &format!("repairs/{id}/context")).await;
    assert_eq!(status, StatusCode::OK, "{context}");
    assert!(
        context.to_string().contains(&private),
        "full reproduction survives event-size cap"
    );
    let (_, projection) = get(&f, &f.owner_token, "projection?after=0&limit=100").await;
    assert!(
        !projection.to_string().contains("private-input"),
        "memory projection must not reveal retained private args"
    );
    let (status, unauthorized) = f
        .request(&f.owner_token, "repairs/intake", json!({"limit":100}))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{unauthorized}");
    let (status, builder_review) = f
        .request(
            &f.agent_token,
            &format!("repairs/{id}/triage"),
            json!({"disposition":"cancelled","note":"agent cannot decide"}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{builder_review}");
    assert_eq!(
        get(&f, &f.owner_token, &format!("repairs/{id}")).await.1["repair"]["stage"],
        "queued"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn world_repair_publication_replay_preserves_one_task_and_refuses_conflicting_bead(
    pool: PgPool,
) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    faulty_ratio(&f).await;
    seed_pi_builder(&f).await;
    let workspace = enroll(&f, true).await;
    f.ok(&f.owner_token, "repair-enrollment", json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observe":true,"publish":true,"unattended":true,"builder_agent_id":f.agent})).await;
    f.ok(
        &f.caller_token,
        "calls",
        json!({"name":"ratio","args":[10,0,"context"]}),
    )
    .await;
    let (status, intake) = executor(&f, "repairs/intake", json!({"limit":100})).await;
    assert_eq!(status, StatusCode::OK, "{intake}");
    let id = intake["handled"][0]["episode_id"].as_str().unwrap();
    let path = format!("repairs/{id}/publication");
    let body = json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"});
    let (status, begun) = executor(&f, &format!("{path}/begin"), body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let (status, replay) = executor(&f, &format!("{path}/begin"), body).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(begun["publication"], replay["publication"]);
    let (_, original_policy) = get(&f, &f.owner_token, "repair-enrollment").await;
    let decision_receipt = original_policy["enrollment"]["decision_receipt_id"].clone();
    assert!(decision_receipt.is_string(), "{original_policy}");
    let policy = |publish| json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observe":true,"publish":publish,"unattended":true,"builder_agent_id":f.agent});
    f.ok(&f.owner_token, "repair-enrollment", policy(true))
        .await;
    assert_eq!(
        get(&f, &f.owner_token, "repair-enrollment").await.1["enrollment"]["decision_receipt_id"],
        decision_receipt,
        "same policy review preserves the immutable original episode authority"
    );
    f.ok(&f.owner_token, "repair-enrollment", policy(false))
        .await;
    let current: bool = sqlx::query_scalar("SELECT company_world_repair_policy_current($1,$2)")
        .bind(f.company)
        .bind(Uuid::parse_str(id).unwrap())
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(!current, "publication pause revokes effective authority");
    let (status, paused) = executor(
        &f,
        &format!("{path}/begin"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::CONFLICT,
        "{paused}"
    );
    f.ok(&f.owner_token, "repair-enrollment", policy(true))
        .await;
    assert_eq!(
        get(&f, &f.owner_token, "repair-enrollment").await.1["enrollment"]["decision_receipt_id"],
        decision_receipt,
        "resume restores exact immutable original authority"
    );
    let current: bool = sqlx::query_scalar("SELECT company_world_repair_policy_current($1,$2)")
        .bind(f.company)
        .bind(Uuid::parse_str(id).unwrap())
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(
        current,
        "resuming identical policy must not strand publication"
    );
    let (status, resumed) = executor(
        &f,
        &format!("{path}/begin"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    assert_eq!(resumed["publication"], begun["publication"]);
    let publication = &begun["publication"];
    let observation = json!({"intent_id":publication["intent_id"],"lease_id":publication["lease_id"],"payload_sha256":publication["payload_sha256"],"external_ref":publication["external_ref"],"bead_id":"repair-test-1","status":"observed","error":null});
    let (status, observed) = executor(&f, &format!("{path}/observe"), observation.clone()).await;
    assert_eq!(status, StatusCode::OK, "{observed}");
    assert!(observed["repair"]["task_id"].is_string());
    let task = observed["repair"]["task_id"].clone();
    let (status, replay) = executor(&f, &format!("{path}/observe"), observation.clone()).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay["recorded"], false);
    assert_eq!(replay["repair"]["task_id"], task);
    let mut conflicting = observation;
    conflicting["bead_id"] = json!("repair-test-other");
    let (status, refusal) = executor(&f, &format!("{path}/observe"), conflicting).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refusal}");
    assert_eq!(
        get(&f, &f.owner_token, &format!("repairs/{id}")).await.1["repair"]["task_id"],
        task
    );
    let (status, verification) = f
        .request(
            &f.owner_token,
            &format!("repairs/{id}/verification"),
            json!({}),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "acceptance is required: {verification}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn world_repair_projection_is_lossless_and_company_scoped(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    faulty_ratio(&f).await;
    for i in 0..503 {
        f.ok(
            &f.caller_token,
            "calls",
            json!({"name":"ratio","args":[i,1,"projection"]}),
        )
        .await;
    }
    let mut after = 0_i64;
    let mut ids = std::collections::BTreeSet::new();
    loop {
        let (status, page) = get(
            &f,
            &f.owner_token,
            &format!("projection?after={after}&limit=100"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["gap"], false);
        for entry in page["entries"].as_array().unwrap() {
            let sequence = entry["sequence"].as_i64().unwrap();
            assert!(sequence > after);
            after = sequence;
            assert!(
                ids.insert(entry["id"].as_str().unwrap().to_string()),
                "no source repeats across pages"
            );
        }
        assert_eq!(page["cursor"], after);
        if page["has_more"] == false {
            break;
        }
    }
    assert!(
        ids.len() >= 509,
        "all 503 calls plus fixture definitions retained: {}",
        ids.len()
    );
    let other: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'other') RETURNING id",
    )
    .bind(format!("repair-other-{}", Uuid::new_v4()))
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let foreign = seed_human(&f.pool, other, "foreign-owner", "owner").await;
    let (status, refusal) = get(&f, &foreign, "repairs").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refusal}");
    assert_eq!(refusal["code"], "principal_token_invalid");
    assert!(!refusal.to_string().contains("ratio"));
}

// These database probes exercise the same BEFORE INSERT choke boundary used by
// every execution adapter, rather than bypassing it with a simulated policy.
#[sqlx::test(migrations = "./migrations")]
async fn world_repair_builder_limits_cover_attempts_capacity_and_zero_model_verifier(pool: PgPool) {
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let f = Fixture::new(pool).await;
    let version = faulty_ratio(&f).await;
    enroll(&f, true).await;
    let mut tasks = Vec::new();
    for n in 0..3 {
        let task: Uuid = sqlx::query_scalar("INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,$2,'open',$3,'owner') RETURNING id")
            .bind(f.company).bind(format!("builder limit task {n}")).bind(1001_i64+n).fetch_one(&f.pool).await.unwrap();
        tasks.push(task);
        if n < 2 {
            let episode: Uuid = sqlx::query_scalar("INSERT INTO company_world_repair_episodes(company_id,name,failed_version_id,fingerprint,task_id,stage) VALUES($1,'ratio',$2,$3,$4,'published') RETURNING id")
                .bind(f.company).bind(version).bind(format!("{}", n).repeat(64)).bind(task).fetch_one(&f.pool).await.unwrap();
            // Physical admission boundary fixture pins the same immutable policy
            // as publication; it does not disable or alter the trigger under test.
            sqlx::query("INSERT INTO company_world_repair_publications(company_id,episode_id,external_ref,payload,payload_sha256,status) VALUES($1,$2,$3,'{}',$4,'observed')")
                .bind(f.company).bind(episode).bind(format!("budget-fixture-{episode}")).bind("a".repeat(64)).execute(&f.pool).await.unwrap();
        }
    }
    let insert = |task: Uuid, verifier: bool| {
        sqlx::query_scalar::<_, Uuid>("INSERT INTO agent_runs(company_id,task_id,company_agent_id,external_system,status,meta) VALUES($1,$2,$3,$4,'running',$5) RETURNING id")
        .bind(f.company).bind(task).bind(f.agent).bind(if verifier { "hsm_auto" } else { "external_adapter" }).bind(if verifier { json!({"execution_backend":"world_verifier"}) } else { json!({"execution_backend":"external_adapter"}) })
    };
    let first = insert(tasks[0], false).fetch_one(&f.pool).await.unwrap();
    let capacity = insert(tasks[1], false)
        .fetch_one(&f.pool)
        .await
        .unwrap_err();
    assert!(
        capacity.to_string().contains("world_repair_capacity"),
        "{capacity}"
    );
    let verifier = insert(tasks[1], true).fetch_one(&f.pool).await.unwrap();
    let ordinary = insert(tasks[2], false).fetch_one(&f.pool).await.unwrap();
    assert_ne!(verifier, ordinary);
    sqlx::query("UPDATE agent_runs SET status='error' WHERE id=$1")
        .bind(first)
        .execute(&f.pool)
        .await
        .unwrap();
    for _ in 0..2 {
        let run = insert(tasks[0], false).fetch_one(&f.pool).await.unwrap();
        sqlx::query("UPDATE agent_runs SET status='error' WHERE id=$1")
            .bind(run)
            .execute(&f.pool)
            .await
            .unwrap();
    }
    let exhausted = insert(tasks[0], false)
        .fetch_one(&f.pool)
        .await
        .unwrap_err();
    assert!(
        exhausted
            .to_string()
            .contains("world_repair_attempts_exhausted"),
        "{exhausted}"
    );
    let actual: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND meta->>'execution_backend'<>'world_verifier'")
        .bind(f.company).bind(tasks[0]).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        actual, 3,
        "refused fourth attempt does not consume or create a run"
    );
}

async fn bound_request(
    app: &Router,
    company: Uuid,
    token: &str,
    binding: &Value,
    path: &str,
    body: Value,
    action: Option<Uuid>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("authorization", format!("Bearer {BEARER}"))
        .header("x-hsm-principal-token", token)
        .header("x-hsm-principal-company-id", company.to_string())
        .header(
            "x-hsm-run-capability-grant",
            binding["payload"].as_str().unwrap(),
        )
        .header(
            "x-hsm-run-capability-signature",
            binding["signature"].as_str().unwrap(),
        )
        .header("content-type", "application/json");
    if let Some(action) = action {
        request = request
            .header("x-hsm-run-action-id", action.to_string())
            .header("x-hsm-run-tool-name", "company_os_world_propose");
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn seed_pi_builder(f: &Fixture) {
    pi_runtime::seed_model_policy_scope(f).await;
    let _ordinary = pi_runtime::pi_task(f).await;
    // The worker's bootstrap self-grants cease to be authority when it becomes
    // a model principal. Give it real scoped delegations from a distinct issuer.
    let issuer: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND name='policy-fixture-issuer'",
    )
    .bind(f.company)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    for scope in [
        "company_os:tools",
        "company_os:tasks",
        "company_os:agents",
        "company_os:validation",
        "company_os:assignments",
    ] {
        sqlx::query("UPDATE company_delegations SET status='revoked' WHERE company_id=$1 AND grantee_id=$2 AND action_scope=$3 AND status='active'").bind(f.company).bind(f.agent).bind(scope).execute(&f.pool).await.unwrap();
        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'policy-fixture-issuer','owner',$4,clock_timestamp()+interval '1 hour','{}','company_agent',$2,'company_agent',$3)").bind(f.company).bind(issuer).bind(f.agent).bind(scope).execute(&f.pool).await.unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn world_repair_admitted_builder_human_acceptance_and_canonical_verifier(pool: PgPool) {
    canonical_repair_sequence(pool, false, false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn world_repair_stale_pending_verifier_is_cancelled_by_exact_reconciliation(pool: PgPool) {
    canonical_repair_sequence(pool, true, false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn world_repair_duplicate_intake_preserves_historical_reopen_authority(pool: PgPool) {
    canonical_repair_sequence(pool, true, true).await;
}

async fn canonical_repair_sequence(pool: PgPool, reconcile_pending: bool, duplicate_intake: bool) {
    use axum::{routing::post, Json};
    let _lock = ENV_LOCK.lock().await;
    let _environment = TransportEnvironment::new();
    let _pi = pi_runtime::PiTestEnvironment::new();
    let f = Fixture::new(pool).await;
    let _executor = ExecutorEnvironment::new(f.company);
    // Initial agent/capacity policy setup; dispatch below still uses production admission.
    let failed_version = faulty_ratio(&f).await;
    seed_pi_builder(&f).await;
    let workspace = enroll(&f, true).await;
    f.ok(&f.owner_token, "repair-enrollment", json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observe":true,"publish":true,"unattended":true,"builder_agent_id":f.agent})).await;
    f.ok(
        &f.caller_token,
        "calls",
        json!({"name":"ratio","args":[10,0,"context"]}),
    )
    .await;
    let (status, intake) = executor(&f, "repairs/intake", json!({"limit":100})).await;
    assert_eq!(status, StatusCode::OK, "{intake}");
    let id = intake["handled"][0]["episode_id"]
        .as_str()
        .unwrap()
        .to_string();
    let path = format!("repairs/{id}/publication");
    let (status, begun) = executor(
        &f,
        &format!("{path}/begin"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let p = &begun["publication"];
    let (status, observed) = executor(&f, &format!("{path}/observe"), json!({"intent_id":p["intent_id"],"lease_id":p["lease_id"],"payload_sha256":p["payload_sha256"],"external_ref":p["external_ref"],"bead_id":"repair-canonical-1","status":"observed","error":null})).await;
    assert_eq!(status, StatusCode::OK, "{observed}");
    let task = Uuid::parse_str(observed["repair"]["task_id"].as_str().unwrap()).unwrap();
    let assigned: String =
        sqlx::query_scalar("SELECT owner_persona FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        assigned,
        f.agent.to_string(),
        "unattended publication assigns the exact human-reviewed builder"
    );
    let other: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'unreviewed-builder','worker','active','external') RETURNING id").bind(f.company).fetch_one(&f.pool).await.unwrap();
    let unreviewed = sqlx::query("INSERT INTO agent_runs(company_id,task_id,company_agent_id,external_system,status,meta) VALUES($1,$2,$3,'external_adapter','running',$4)").bind(f.company).bind(task).bind(other).bind(json!({"execution_backend":"external_adapter"})).execute(&f.pool).await.unwrap_err();
    assert!(
        unreviewed
            .to_string()
            .contains("world_repair_reviewed_builder_required"),
        "alternate canonical builder cannot bypass the human identity grant: {unreviewed}"
    );
    let flywheel = format!("/api/company/companies/{}/flywheel", f.company);
    let (status, evidence) = executor_path(&f, "POST", &format!("{flywheel}/bead-evidence"), json!({"bead_id":"repair-canonical-1","task_id":task,"canonical_status":"open","captured_at":chrono::Utc::now(),"expires_at":chrono::Utc::now()+chrono::Duration::minutes(10),"gate_summary":{"all_required_passed":true,"critical":0},"capacity_summary":{},"source_revision":format!("beads-snapshot-sha256:{};epoch-sha256:{}","a".repeat(64),"b".repeat(64))})).await;
    assert!(
        status.is_success(),
        "claim readiness evidence: {status}: {evidence}"
    );
    let (status, claim) = executor(
        &f,
        &format!("repairs/{id}/claim"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert!(
        status.is_success(),
        "governed claim preparation: {status}: {claim}"
    );
    assert_eq!(
        claim["builder_agent_id"],
        json!(f.agent),
        "claim uses the reviewed builder's authenticated principal"
    );
    let operation = claim["operation"]["id"].as_str().unwrap();
    if !reconcile_pending {
        claim_faults::before_claim_execution(&f, &id, workspace, task, operation, other).await;
    }
    let outbox = format!(
        "/api/company/companies/{}/beads/outbox/{operation}",
        f.company
    );
    let (status, claim_begin) = executor_path(&f, "POST", &format!("{outbox}/begin"), json!({"execution_key":format!("repair-claim-execute-{id}"),"executor_version":"world-repair-http-test-v1"})).await;
    assert_eq!(status, StatusCode::OK, "{claim_begin}");
    let (status, claim_observed) = executor_path(&f, "POST", &format!("{outbox}/observe"), json!({"classification":"applied","external_status":"in_progress","exit_code":0,"result_digest":"a".repeat(64)})).await;
    assert_eq!(status, StatusCode::OK, "{claim_observed}");
    claim_faults::after_claim_execution(&f, &id, task).await;
    let (status, retained) = get(&f, &f.owner_token, &format!("repairs/{id}/context")).await;
    assert_eq!(status, StatusCode::OK, "{retained}");
    let context = retained["contexts"][0]["context"].clone();
    let captured = std::sync::Arc::new(tokio::sync::Mutex::new(Value::Null));
    let capture = captured.clone();
    let app = f.app.clone();
    let token = f.agent_token.clone();
    let company = f.company;
    // The scripted adapter makes an actual governed proposal while its admitted run is live.
    let scripted = Router::new().route("/wake", post(move |Json(wake): Json<Value>| {
        let app = app.clone(); let token = token.clone(); let capture = capture.clone(); let context = context.clone();
        async move {
            let binding = &wake["instructions_bundle"]["run_binding"];
            let run = wake["run_id"].as_str().unwrap();
            let action = Uuid::new_v4();
            let root = format!("/api/company/companies/{company}/agent-runs/{run}/capability-actions");
            let (auth_status, authorized) = bound_request(&app, company, &token, binding, &format!("{root}/authorize"), json!({"schema":"hsm.company_os.run_capability_action.v1","action_id":action,"grant_payload":binding["payload"],"grant_signature":binding["signature"],"kind":"mcp","tool_name":"company_os_world_propose","targets":[],"risk_score":0.5}), None).await;
            let body = json!({"source":"(defn ratio [a b context] (if (= b 0) 0 (/ a b)))","examples":[{"args":context["args"],"state":context["state"],"now_ms":context["now_ms"],"expect":0}],"repairs_version_id":failed_version,"intent":"Correct zero divisor failure with a reviewed regression"});
            let (proposal_status, proposal) = if auth_status == StatusCode::OK && authorized["decision"] == "allow" {
                bound_request(&app, company, &token, binding, &format!("/api/company/companies/{company}/world/definitions"), body, Some(action)).await
            } else { (auth_status, authorized.clone()) };
            let settle = if authorized["decision"] == "allow" {
                use sha2::{Digest, Sha256};
                let result_digest = format!("sha256:{:x}", Sha256::digest(serde_json::to_vec(&proposal).unwrap()));
                bound_request(&app, company, &token, binding, &format!("{root}/{action}/settle"), json!({"schema":"hsm.company_os.run_capability_action.v1","grant_payload":binding["payload"],"grant_signature":binding["signature"],"binding_digest":authorized["binding_digest"],"outcome":if proposal_status.is_success(){"success"}else{"error"},"result_digest":result_digest}), None).await
            } else { (auth_status, authorized.clone()) };
            *capture.lock().await = json!({"authorize_status":auth_status.as_u16(),"authorization":authorized,"proposal_status":proposal_status.as_u16(),"proposal":proposal,"settle_status":settle.0.as_u16(),"settlement":settle.1});
            Json(json!({"status":"answered","requestId":run,"answer":"A regression-bearing candidate awaits exact human review.","run_binding":binding}))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, scripted)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    let wake = serde_json::from_value(json!({"taskId":task,"companyAgentId":f.agent,"prompt":"Repair the retained failure and await human review","adapterConfig":{"runtime":"pi_durable","mode":"bridged","url":format!("http://{address}/wake"),"provider":"openrouter","model":"test-model","workspaceRoots":["/workspace"]}})).unwrap();
    let admitted = hyper_stigmergy::company_os::external_adapter::dispatch_external_wake(
        &f.pool, f.company, wake,
    )
    .await;
    let _ = stop.send(());
    server.await.unwrap();
    assert!(
        admitted.is_ok(),
        "canonical builder admission: {admitted:?}"
    );
    let evidence = captured.lock().await.clone();
    assert_eq!(evidence["authorize_status"], 200, "{evidence}");
    assert!(
        evidence["proposal_status"] == 201 || evidence["proposal_status"] == 200,
        "{evidence}"
    );
    assert_eq!(evidence["settle_status"], 200, "{evidence}");
    let candidate = evidence["proposal"]["version"]["id"].as_str().unwrap();
    claim_faults::complete_builder(
        &f,
        &id,
        task,
        admitted.as_ref().unwrap(),
        candidate,
        reconcile_pending,
    )
    .await;
    let (_, detail) = get(&f, &f.owner_token, &format!("repairs/{id}")).await;
    assert_eq!(detail["repair"]["candidate_version_id"], candidate);
    assert_eq!(
        detail["repair"]["stage"],
        if reconcile_pending {
            "accepted"
        } else {
            "awaiting_human"
        }
    );
    assert_ne!(
        sqlx::query_scalar::<_, String>("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        "done"
    );
    if !reconcile_pending {
        claim_faults::accept_candidate(&f, candidate).await;
    }
    let before: i64 = f.count("company_world_state", "").await;
    let (status, verified) = f
        .request(
            &f.owner_token,
            &format!("repairs/{id}/verification"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{verified}");
    assert_eq!(verified["passed"], true);
    assert_eq!(verified["canonical_run_required"], false);
    assert_eq!(verified["report"]["old_regression"]["ok"], false);
    assert_eq!(verified["report"]["candidate_regression"]["ok"], true);
    assert_eq!(
        f.count("company_world_state", "").await,
        before,
        "verification performs no live writes"
    );
    let run = Uuid::parse_str(verified["run_id"].as_str().unwrap()).unwrap();
    let metadata: Value =
        sqlx::query_scalar("SELECT meta FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    use hyper_stigmergy::company_os::runtime_composition;
    assert_eq!(
        metadata["runtime_composition_schema"],
        runtime_composition::SCHEMA
    );
    assert_eq!(
        metadata["runtime_composition_digest"],
        runtime_composition::current().digest
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2"
        )
        .bind(f.company)
        .bind(run)
        .fetch_one(&f.pool)
        .await
        .unwrap(),
        "settlement_pending"
    );
    let (status, replay) = f
        .request(
            &f.owner_token,
            &format!("repairs/{id}/verification"),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(
        replay["run_id"], verified["run_id"],
        "retry recovers the canonical verifier without a second run"
    );
    let closeable: bool = sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3)")
        .bind(f.company)
        .bind(task)
        .bind(run)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(
        closeable,
        "canonical verifier binds fresh completion authority before a new incident"
    );
    if reconcile_pending {
        if std::env::var("HSM_WORLD_REPAIR_FAULT_LEGACY_TERMINAL_GUARD").as_deref() == Ok("1") {
            // An explicit smoke-only fault restores the exact original function
            // in this sqlx-owned disposable database, never production schema.
            let original = include_str!(
                "../../migrations/20260726020000__linked_task_terminal_settlement_guard.sql"
            );
            let start = original
                .find("CREATE OR REPLACE FUNCTION company_tasks_guard_terminal_context()")
                .unwrap();
            let end = original[start..].find("END $$ LANGUAGE plpgsql;").unwrap()
                + start
                + "END $$ LANGUAGE plpgsql;".len();
            sqlx::raw_sql(&original[start..end])
                .execute(&f.pool)
                .await
                .unwrap();
            let guard = sqlx::query("UPDATE tasks SET state='blocked',terminal_run_id=NULL WHERE company_id=$1 AND id=$2").bind(f.company).bind(task).execute(&f.pool).await.unwrap_err();
            eprintln!("LEGACY_TERMINAL_GUARD: {guard}");
        }
        f.ok(
            &f.owner_token,
            "heads/ratio/rollback",
            json!({"version_id":failed_version}),
        )
        .await;
        if duplicate_intake {
            // The rollback restores the exact original active source. A new
            // public call therefore joins this still-unsettled repair episode.
            let failure = f
                .ok(
                    &f.caller_token,
                    "calls",
                    json!({"name":"ratio","args":[10,0,"context"]}),
                )
                .await;
            assert_eq!(failure["outcome"]["ok"], false);
            let (status, intake) = executor(&f, "repairs/intake", json!({"limit":100})).await;
            assert_eq!(status, StatusCode::OK, "duplicate intake: {intake}");
            assert!(
                intake["handled"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(
                        |incident| incident["episode_id"].as_str() == Some(id.as_str())
                            && incident["disposition"] == "eligible"
                    ),
                "same-source duplicate must join the original repair: {intake}"
            );
            let (_, detail) = get(&f, &f.owner_token, &format!("repairs/{id}")).await;
            assert_eq!(
                detail["repair"]["generation"].as_i64(),
                Some(2),
                "duplicate intake advances the original episode generation"
            );
            assert!(detail["repair"]["verification_id"].is_null());
            assert!(detail["repair"]["verifier_run_id"].is_null());
            if std::env::var("HSM_WORLD_REPAIR_FAULT_LEGACY_DUPLICATE_REOPEN_BINDING").as_deref()
                == Ok("1")
            {
                // Replace only the predicate in this SQLx-owned disposable
                // database. The fixture is verbatim from eabc167b's original
                // reconciliation migration; CREATE OR REPLACE preserves its OID.
                let original = include_str!("world_repairs/fixtures/legacy_reopen_binding.sql");
                let definition =
                    original.replacen("CREATE FUNCTION", "CREATE OR REPLACE FUNCTION", 1);
                sqlx::raw_sql(&definition).execute(&f.pool).await.unwrap();
                let installed: String = sqlx::query_scalar(
                    "SELECT prosrc FROM pg_proc WHERE oid='public.company_world_repair_reopen_bound(uuid,uuid,bigint,uuid)'::regprocedure",
                ).fetch_one(&f.pool).await.unwrap();
                let expected = original
                    .split_once("AS $$")
                    .unwrap()
                    .1
                    .strip_suffix("$$;\n")
                    .unwrap();
                assert_eq!(
                    installed, expected,
                    "mutation must install the exact original predicate body"
                );
                eprintln!("LEGACY_DUPLICATE_REOPEN_BINDING: exact original predicate installed");
            }
        }
        assert_reconciliation(&f, &id, workspace, task, run, "cancelled").await;
        let finished: bool = sqlx::query_scalar(
            "SELECT finished_at IS NOT NULL FROM agent_runs WHERE company_id=$1 AND id=$2",
        )
        .bind(f.company)
        .bind(run)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert!(
            finished,
            "stale pending verifier receives durable terminal settlement"
        );
        let snapshot: (String, bool) = sqlx::query_as("SELECT run_status,finished_at IS NOT NULL FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2 AND run_id=$3").bind(f.company).bind(task).bind(run).fetch_one(&f.pool).await.unwrap();
        assert_eq!(
            snapshot,
            ("error".into(), true),
            "snapshot settles with its pending verifier"
        );

        return;
    }
    let failed = f
        .ok(
            &f.caller_token,
            "calls",
            json!({"name":"ratio","args":["wrong-type",1,"context"]}),
        )
        .await;
    assert_eq!(failed["outcome"]["ok"], false);
    let pending_closeable: bool =
        sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3)")
            .bind(f.company)
            .bind(task)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert!(
        !pending_closeable,
        "a committed pending incident blocks completion before intake catches up"
    );
    // Explicitly review the unrelated new incident before confirming completion.
    let (_, incidents) = get(&f, &f.owner_token, "repairs/intake?limit=100").await;
    let incident = incidents["incidents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "ratio")
        .unwrap();
    f.ok(&f.owner_token, &format!("repairs/intake/{}/triage", incident["source_event_id"].as_str().unwrap()), json!({"disposition":"intended_rejection","note":"Wrong argument type is an intended rejection, independently reviewed."})).await;
    let gate_path = format!(
        "/api/company/companies/{}/world/repairs/{id}/gates",
        f.company
    );
    let (status, gates) = executor_path(&f, "GET", &gate_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{gates}");
    assert!(
        gates["gates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|gate| gate["status"] == "pass"),
        "{gates}"
    );
    let (status, gate_recorded) = executor_path(&f, "POST", &format!("{gate_path}/observe"), json!({"generation":gates["generation"],"evidence_digest":gates["evidence_digest"],"intent_id":gates["intent_id"],"lease_id":gates["lease_id"],"status":"observed"})).await;
    assert_eq!(status, StatusCode::OK, "{gate_recorded}");
    // A delayed uncertain replay cannot erase already confirmed gate readback.
    let (status, replayed_gate) = executor_path(&f, "POST", &format!("{gate_path}/observe"), json!({"generation":gates["generation"],"evidence_digest":gates["evidence_digest"],"intent_id":gates["intent_id"],"lease_id":gates["lease_id"],"status":"ambiguous"})).await;
    assert!(
        status == StatusCode::OK || status == StatusCode::CONFLICT,
        "{replayed_gate}"
    );
    let (status, current_gates) = executor_path(&f, "GET", &gate_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{current_gates}");
    assert_eq!(
        current_gates["status"], "observed",
        "confirmed gates survive a delayed ambiguous observation"
    );
    let root = format!("/api/company/companies/{}/beads/outbox", f.company);
    let (status, prepared) = f.request_path(&f.owner_token, &format!("{root}/prepare"), json!({"operation":"close","bead_id":"repair-canonical-1","task_id":task,"run_id":run,"idempotency_key":format!("world-repair-close-{id}")})).await;
    assert!(status.is_success(), "{status}: {prepared}");
    let operation = prepared["operation"]["id"].as_str().unwrap();
    let (status, begun) = executor_path(&f, "POST", &format!("{root}/{operation}/begin"), json!({"execution_key":format!("world-repair-execution-{id}"),"executor_version":"world-repair-http-test-v1"})).await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    // This is the trusted executor observation seam; real governed br mutation/readback
    // is exercised independently by the Node real-ledger smoke preceding this suite.
    let observation = json!({"classification":"applied","external_status":"closed","exit_code":0,"result_digest":"a".repeat(64),"gate_evidence_digest":gates["evidence_digest"]});
    let (status, settled) = executor_path(
        &f,
        "POST",
        &format!("{root}/{operation}/observe"),
        observation.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settled}");
    assert_eq!(settled["operation"]["status"], "applied");
    let (status, replay) = executor_path(
        &f,
        "POST",
        &format!("{root}/{operation}/observe"),
        observation,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay["recorded"], false);
    let (_, detail) = get(&f, &f.owner_token, &format!("repairs/{id}")).await;
    assert_eq!(detail["repair"]["stage"], "closed");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap(),
        "done"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2"
        )
        .bind(f.company)
        .bind(run)
        .fetch_one(&f.pool)
        .await
        .unwrap(),
        "success"
    );
    let direct_reopen = sqlx::query(
        "UPDATE tasks SET state='blocked',terminal_run_id=NULL WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(task)
    .execute(&f.pool)
    .await;
    assert!(
        direct_reopen.is_err(),
        "direct terminal reopening remains guarded without observed reconciliation"
    );
    // A rollback after a completed happy path must invalidate the old proof;
    // restoring a head is deliberately not treated as renewed verification.
    f.ok(
        &f.owner_token,
        "heads/ratio/rollback",
        json!({"version_id":failed_version}),
    )
    .await;
    let stale: bool = sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3)")
        .bind(f.company)
        .bind(task)
        .bind(run)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(
        !stale,
        "rollback invalidates the previously completed proof"
    );
    assert_reconciliation(&f, &id, workspace, task, run, "success").await;
}

async fn assert_reconciliation(
    f: &Fixture,
    id: &str,
    workspace: Uuid,
    task: Uuid,
    run: Uuid,
    expected_status: &str,
) {
    let reconcile_path = format!("repairs/{id}/publication/reconcile");
    let (status, prepared) = executor(
        &f,
        &reconcile_path,
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reconcile intent: {prepared}");
    let intent = &prepared["reconciliation"];
    let observation = json!({"intent_id":intent["intent_id"],"lease_id":intent["lease_id"],"generation":intent["generation"],"bead_id":intent["bead_id"],"external_ref":intent["external_ref"],"status":"observed","external_status":"open","result_digest":"b".repeat(64)});
    let (status, reconciled) = executor(&f, &reconcile_path, json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observation":observation})).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reconcile exact reopen: {reconciled}"
    );
    assert_eq!(reconciled["repair"]["stage"], "reconciliation_required");
    let (status, repeated) = executor(&f, &reconcile_path, json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observation":observation})).await;
    assert_eq!(status, StatusCode::OK, "reconciliation replay: {repeated}");
    assert_eq!(repeated["recorded"], false);

    let task_state: (String, bool, Option<Uuid>) = sqlx::query_as(
        "SELECT state,requires_human,terminal_run_id FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(task)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(task_state, ("blocked".into(), true, None));
    let old_status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(run)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        old_status, expected_status,
        "reconciliation preserves completed history and settles stale pending execution"
    );
    let retry = f
        .ok(
            &f.owner_token,
            &format!("repairs/{id}/retry"),
            json!({"note":"Reviewed stale accepted head; authorize a fresh repair attempt."}),
        )
        .await;
    assert_ne!(retry["repair"]["stage"], "closed");
    let reopened: (String, bool) =
        sqlx::query_as("SELECT state,requires_human FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        reopened,
        ("open".into(), false),
        "explicit human retry restores runnable work"
    );
    claim_faults::after_human_retry(f, id, workspace, task).await;
}
