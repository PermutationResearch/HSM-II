//! Public claim fencing and renewed-generation admission; shared real PG fixture.
use super::*;

pub(super) async fn before_claim_execution(
    f: &Fixture,
    id: &str,
    workspace: Uuid,
    task: Uuid,
    operation: &str,
    other: Uuid,
) {
    let token = format!("hsmp_unreviewed_{}", Uuid::new_v4().simple());
    let mut tx = f.pool.begin().await.unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(f.company)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_principal_token_issue($1,'unreviewed-builder',$2,720::bigint,'fixture','company_agent',$3)").bind(f.company).bind(hash_principal_token(&token)).bind(other).execute(&mut *tx).await.unwrap();
    sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id) SELECT $1,'policy-fixture-issuer','unreviewed-builder','company_os:validation',clock_timestamp()+interval '1 hour','{}','company_agent',id,'company_agent',$2 FROM company_agents WHERE company_id=$1 AND name='policy-fixture-issuer'").bind(f.company).bind(other).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    let path = format!(
        "/api/company/companies/{}/world/repairs/{id}/claim",
        f.company
    );
    let (status, refused) = executor_path_as(
        f,
        &token,
        "POST",
        &path,
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "unreviewed builder: {refused}"
    );
    assert_eq!(
        refused["code"], "repair_builder_policy_required",
        "valid agent delegation cannot substitute for the exact reviewed builder"
    );

    let policy = |publish| json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger","observe":true,"publish":publish,"unattended":true,"builder_agent_id":f.agent});
    pause_concurrent_admission(f, task).await;
    f.ok(&f.owner_token, "repair-enrollment", policy(false))
        .await;
    let outbox = format!(
        "/api/company/companies/{}/beads/outbox/{operation}/begin",
        f.company
    );
    let (status, refused) = executor_path(f, "POST", &outbox, json!({"execution_key":format!("paused-claim-{id}"),"executor_version":"world-repair-http-test-v1"})).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "paused prepared claim: {refused}"
    );
    assert!(
        refused.to_string().contains("world_repair_claim_stale"),
        "{refused}"
    );
    let dispatch = format!(
        "/api/company/companies/{}/world/repairs/{id}/dispatch",
        f.company
    );
    let (status, refused) = executor_path(f, "GET", &dispatch, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "paused dispatch: {refused}");
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->'execution_intent'->>'boundary'='world_repair_dispatch'")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "paused dispatch appends its durable task refusal after rollback"
    );
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->'execution_intent'->>'boundary'='beads_outbox'")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert!(
        receipts > 0,
        "paused outbox execution refusal is durably ledgered"
    );
    let paused_run = sqlx::query("INSERT INTO agent_runs(company_id,task_id,company_agent_id,external_system,status,meta) VALUES($1,$2,$3,'external_adapter','running',$4)").bind(f.company).bind(task).bind(f.agent).bind(json!({"execution_backend":"external_adapter"})).execute(&f.pool).await.unwrap_err();
    assert!(
        paused_run.to_string().contains("beads_not_enrolled"),
        "physical admission refuses paused policy: {paused_run}"
    );
    f.ok(&f.owner_token, "repair-enrollment", policy(true))
        .await;
}

pub(super) async fn after_human_retry(f: &Fixture, id: &str, workspace: Uuid, task: Uuid) {
    // Refresh trusted external readiness after the observed reopen. The old
    // applied claim remains immutable history, never fresh-generation authority.
    let path = format!(
        "/api/company/companies/{}/flywheel/bead-evidence",
        f.company
    );
    let (status, evidence) = executor_path(f, "POST", &path, json!({"bead_id":"repair-canonical-1","task_id":task,"canonical_status":"open","captured_at":chrono::Utc::now(),"expires_at":chrono::Utc::now()+chrono::Duration::minutes(10),"gate_summary":{"all_required_passed":false,"critical":1},"capacity_summary":{},"source_revision":format!("beads-snapshot-sha256:{};epoch-sha256:{}","e".repeat(64),"f".repeat(64))})).await;
    assert!(
        status.is_success(),
        "temporary failed readiness: {evidence}"
    );
    let (status, refusal) = executor(
        f,
        &format!("repairs/{id}/claim"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "temporary gate refusal: {refusal}"
    );
    assert_eq!(refusal["reason"], "beads_evidence_not_current", "{refusal}");
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->'execution_intent'->>'boundary'='world_repair_claim' AND payload->'detail'->>'reason'='beads_evidence_not_current'")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "temporary refusal remains durable without consuming the generation key"
    );
    let (status, evidence) = executor_path(f, "POST", &path, json!({"bead_id":"repair-canonical-1","task_id":task,"canonical_status":"open","captured_at":chrono::Utc::now(),"expires_at":chrono::Utc::now()+chrono::Duration::minutes(10),"gate_summary":{"all_required_passed":true,"critical":0},"capacity_summary":{},"source_revision":format!("beads-snapshot-sha256:{};epoch-sha256:{}","c".repeat(64),"d".repeat(64))})).await;
    assert!(status.is_success(), "reopened readiness: {evidence}");
    let old: Uuid = sqlx::query_scalar("SELECT operation_id FROM company_world_repair_claim_bindings WHERE company_id=$1 AND episode_id=$2 ORDER BY generation LIMIT 1").bind(f.company).bind(Uuid::parse_str(id).unwrap()).fetch_one(&f.pool).await.unwrap();
    let (status, prepared) = executor(
        f,
        &format!("repairs/{id}/claim"),
        json!({"workspace_id":workspace,"ledger_path":"/private/tmp/repair-test-ledger"}),
    )
    .await;
    assert!(
        status.is_success(),
        "fresh claim after explicit human retry: {status}: {prepared}"
    );
    assert_ne!(
        prepared["operation"]["id"],
        old.to_string(),
        "new generation receives a distinct governed claim intent"
    );
    let historical: String = sqlx::query_scalar(
        "SELECT status FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(old)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        historical, "applied",
        "retry must not rewrite the old observed claim"
    );
    let current: bool = sqlx::query_scalar("SELECT company_world_repair_claim_current($1,$2)")
        .bind(f.company)
        .bind(Uuid::parse_str(prepared["operation"]["id"].as_str().unwrap()).unwrap())
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(
        current,
        "renewed claim binds current reviewed generation and policy"
    );
}

// Physical admission is the database choke shared by every canonical adapter.
// A test-owned pause transaction holds the exact projection/world fence used
// by human enrollment, then a real canonical INSERT must await and re-read it.
async fn pause_concurrent_admission(f: &Fixture, task: Uuid) {
    if std::env::var("HSM_WORLD_REPAIR_FAULT_LEGACY_ADMISSION_FENCE").as_deref() == Ok("1") {
        sqlx::raw_sql(include_str!("fixtures/legacy_builder_admission.sql"))
            .execute(&f.pool)
            .await
            .unwrap();
        eprintln!("LEGACY_ADMISSION_FENCE: exact pre-fence function installed");
    }
    let mut pause = f.pool.begin().await.unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *pause)
        .await
        .unwrap();
    sqlx::query("SELECT next_sequence FROM company_world_projection_counters WHERE company_id=$1 FOR UPDATE").bind(f.company).fetch_one(&mut *pause).await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text,6120917331))")
        .bind(f.company.to_string())
        .execute(&mut *pause)
        .await
        .unwrap();
    sqlx::query("UPDATE company_world_repair_enrollment SET publish=false WHERE company_id=$1")
        .bind(f.company)
        .execute(&mut *pause)
        .await
        .unwrap();
    let pool = f.pool.clone();
    let company = f.company;
    let agent = f.agent;
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut admission = tokio::spawn(async move {
        let mut connection = pool.acquire().await.unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *connection)
            .await
            .unwrap();
        let _ = started.send(pid);
        sqlx::query("INSERT INTO agent_runs(company_id,task_id,company_agent_id,external_system,status,meta) VALUES($1,$2,$3,'external_adapter','running',$4)").bind(company).bind(task).bind(agent).bind(json!({"execution_backend":"external_adapter"})).execute(&mut *connection).await
    });
    let waiter = ready.await.unwrap();
    let waited = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let blocked: bool = sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1))")
                .bind(waiter)
                .bind(holder)
                .fetch_one(&f.pool)
                .await
                .unwrap();
            if blocked {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .is_ok();
    // Release the held transaction before any assertion, and own/join the
    // admitted work even when the waiting assertion or completion fails.
    pause.commit().await.unwrap();
    let result = match tokio::time::timeout(std::time::Duration::from_secs(5), &mut admission).await
    {
        Ok(result) => result.unwrap(),
        Err(_) => {
            admission.abort();
            let _ = admission.await;
            panic!("pause/admission work did not finish after fence release");
        }
    };
    assert!(
        waited,
        "canonical admission must wait for the test-owned pause fence"
    );
    let refusal =
        result.expect_err("committed pause must refuse canonical admission after waiting");
    assert!(
        refusal.to_string().contains("beads_not_enrolled"),
        "{refusal}"
    );
    let running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND status='running'",
    )
    .bind(f.company)
    .bind(task)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        running, 0,
        "committed pause cannot leak an admitted builder"
    );
}

pub(super) async fn after_claim_execution(f: &Fixture, id: &str, task: Uuid) {
    let path = format!(
        "/api/company/companies/{}/world/repairs/{id}/dispatch",
        f.company
    );
    let (status, plan) = executor_path(f, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "selected builder dispatch: {plan}");
    assert_eq!(plan["kind"], "external");
    assert_eq!(plan["task_id"], json!(task));
    assert_eq!(plan["builder_agent_id"], json!(f.agent));
    assert_eq!(
        plan["path"],
        format!("/api/company/companies/{}/external-adapter/wake", f.company)
    );
    assert_eq!(plan["body"]["taskId"], json!(task));
    assert_eq!(plan["body"]["companyAgentId"], json!(f.agent));
}

pub(super) async fn complete_builder(
    f: &Fixture,
    id: &str,
    task: Uuid,
    admitted: &Value,
    candidate: &str,
    accept_before_handoff: bool,
) {
    if accept_before_handoff {
        f.ok(
            &f.owner_token,
            &format!("definitions/{candidate}/decision"),
            json!({"decision":"accept"}),
        )
        .await;
    }
    let (status, refusal) = f
        .request(
            &f.owner_token,
            &format!("repairs/{id}/verification"),
            json!({}),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "live builder verification: {refusal}"
    );
    assert_eq!(refusal["code"], "repair_builder_running", "{refusal}");
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' AND payload->'detail'->>'code'='repair_builder_running'")
        .bind(f.company).bind(task).fetch_one(&f.pool).await.unwrap();
    assert_eq!(
        receipts, 1,
        "early verification refusal is durable after rollback"
    );
    let run = admitted["run"]["id"]
        .as_str()
        .expect("canonical admitted builder run id");
    let root = format!(
        "/api/company/companies/{}/agent-runs/{run}/external-adapter",
        f.company
    );
    // A real owner membership may attest the scripted local runner through
    // ordinary connectors admission; this never updates run/task rows directly.
    let (status, claimed) = f
        .request_path(
            &f.owner_token,
            &format!("{root}/claim"),
            json!({"runnerId":"scripted-world-repair-builder"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "runner claim callback: {claimed}");
    let (status, completed) = f.request_path(&f.owner_token, &format!("{root}/complete"), json!({"runnerId":"scripted-world-repair-builder","status":"success","summary":"Regression candidate proposed; awaiting separate human review."})).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "runner complete callback: {completed}"
    );
    assert_eq!(
        completed["run"]["status"], "success",
        "builder execution finishes at handoff; verifier owns external closure"
    );
    let finished: bool = sqlx::query_scalar(
        "SELECT finished_at IS NOT NULL FROM agent_runs WHERE company_id=$1 AND id=$2",
    )
    .bind(f.company)
    .bind(Uuid::parse_str(run).unwrap())
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(
        finished,
        "builder handoff must leave no unfinished settlement run"
    );
    let (status, detail) = get(f, &f.owner_token, &format!("repairs/{id}")).await;
    assert_eq!(status, StatusCode::OK, "builder handoff: {detail}");
    assert_eq!(
        detail["repair"]["stage"],
        if accept_before_handoff {
            "accepted"
        } else {
            "awaiting_human"
        },
        "handoff preserves a committed human decision"
    );
    let handoff: (String, bool) =
        sqlx::query_as("SELECT state,requires_human FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(f.company)
            .bind(task)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(
        handoff,
        ("blocked".into(), true),
        "builder completion parks for human review instead of canonical completion"
    );
}

pub(super) async fn accept_candidate(f: &Fixture, candidate: &str) {
    f.ok(
        &f.owner_token,
        &format!("definitions/{candidate}/decision"),
        json!({"decision":"accept"}),
    )
    .await;
}
