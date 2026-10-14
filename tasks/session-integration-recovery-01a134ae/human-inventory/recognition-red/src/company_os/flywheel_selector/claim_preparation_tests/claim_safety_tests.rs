use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_two_task_claim_offers_reserve_one_company_slot(pool: PgPool) {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('claim-capacity-reservation','Claim Capacity Reservation') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,1,100)")
            .bind(company_id).execute(&pool).await.unwrap();
    let first_agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,capabilities,budget_monthly_cents) VALUES($1,'capacity-worker-a','active','rust',10000) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let second_agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,status,capabilities,budget_monthly_cents) VALUES($1,'capacity-worker-b','active','rust',10000) RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let first_token = "hsmp_claim_capacity_worker_a";
    let second_token = "hsmp_claim_capacity_worker_b";
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'capacity-worker-a',$2,'test','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(first_token)).bind(first_agent_id).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'capacity-worker-b',$2,'test','company_agent',$3)")
            .bind(company_id).bind(hash_principal_token(second_token)).bind(second_agent_id).execute(&pool).await.unwrap();
    let first_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'First','open',1,'capacity-worker-a','[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let second_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number,owner_persona,capability_refs) VALUES($1,'Second','open',2,'capacity-worker-b','[{\"kind\":\"skill\",\"ref\":\"rust\"}]') RETURNING id",
        ).bind(company_id).fetch_one(&pool).await.unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-claim-capacity-reservation"),
        Some(pool.clone()),
    );
    let now = super::database_now(&pool).await;
    for (bead_id, task_id) in [
        ("hsm-capacity-first", first_task),
        ("hsm-capacity-second", second_task),
    ] {
        link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
            .await
            .unwrap();
        let (status, body) = bead_evidence_request(
            state.clone(),
            company_id,
            json!({
                "bead_id":bead_id,"task_id":task_id,
                "canonical_status":"in_progress",
                "captured_at":now,"expires_at":now + chrono::Duration::hours(1),
                "gate_summary":{"all_required_passed":true,"critical":0},
                "capacity_summary":{"agents":1},
                "source_revision":super::super::tests::test_beads_source_revision(&format!("capacity:{bead_id}"))
            }),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }

    let (first, second) = tokio::join!(
        direct_claim_request(
            state.clone(),
            company_id,
            json!({"task_id":first_task,"bead_id":"hsm-capacity-first","idempotency_key":"capacity-first"}),
            Some(first_token),
        ),
        direct_claim_request(
            state.clone(),
            company_id,
            json!({"task_id":second_task,"bead_id":"hsm-capacity-second","idempotency_key":"capacity-second"}),
            Some(second_token),
        ),
    );
    let results = [first, second];
    assert_eq!(
        results
            .iter()
            .filter(|(status, _)| *status == StatusCode::CREATED)
            .count(),
        1
    );
    let refusal = results
        .iter()
        .find(|(status, _)| *status == StatusCode::CONFLICT)
        .expect("one concurrent offer must be capacity-refused");
    assert_eq!(refusal.1["reason"], "company_capacity_unavailable");
    let counts: (i64, i64) = sqlx::query_as(
            r#"SELECT
                 (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
                 (SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_claim_refused')"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(counts, (1, 1));

    let occupied_task: Uuid = sqlx::query_scalar(
        "SELECT task_id FROM company_bead_outbox_operations WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (waiting_task, waiting_bead, waiting_token) = if occupied_task == first_task {
        (second_task, "hsm-capacity-second", second_token)
    } else {
        (first_task, "hsm-capacity-first", first_token)
    };

    // During the executor handoff, READ COMMITTED observers see the old
    // open+reserved state until the in_progress+running transaction
    // commits. Capacity must remain occupied on both sides of that edge.
    let mut transition = pool.begin().await.unwrap();
    sqlx::query("UPDATE tasks SET state='in_progress' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(occupied_task)
        .execute(&mut *transition)
        .await
        .unwrap();
    sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm')",
        )
        .bind(company_id)
        .bind(occupied_task)
        .execute(&mut *transition)
        .await
        .unwrap();

    let (before_commit_status, before_commit) = direct_claim_request(
        state.clone(),
        company_id,
        json!({
            "task_id":waiting_task,
            "bead_id":waiting_bead,
            "idempotency_key":"capacity-during-transition",
        }),
        Some(waiting_token),
    )
    .await;
    assert_eq!(
        before_commit_status,
        StatusCode::CONFLICT,
        "{before_commit}"
    );
    assert_eq!(before_commit["reason"], "company_capacity_unavailable");

    transition.commit().await.unwrap();
    let (after_commit_status, after_commit) = direct_claim_request(
        state,
        company_id,
        json!({
            "task_id":waiting_task,
            "bead_id":waiting_bead,
            "idempotency_key":"capacity-after-transition",
        }),
        Some(waiting_token),
    )
    .await;
    assert_eq!(after_commit_status, StatusCode::CONFLICT, "{after_commit}");
    assert_eq!(after_commit["reason"], "company_capacity_unavailable");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn eligibility_evaluation_has_no_outbox_or_refusal_effects(pool: PgPool) {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::claim_preparation::{
        evaluate_claim_eligibility_tx, ClaimEligibilityRequest, ClaimPreparationError,
    };
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('claim-eligibility-pure','Claim Eligibility Pure') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,10)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'eligibility-worker','active',1000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let principal_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'eligibility-worker',$2,'test','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(hash_principal_token("hsmp_claim_eligibility_pure"))
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Eligible','open',1,'eligibility-worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-eligibility-pure",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-claim-eligibility-pure"),
        Some(pool.clone()),
    );
    let now = super::database_now(&pool).await;
    let (evidence_status, evidence) = bead_evidence_request(
        state,
        company_id,
        json!({
            "bead_id":"hsm-eligibility-pure","task_id":task_id,
            "canonical_status":"in_progress",
            "captured_at":now,"expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":1},
            "source_revision":super::super::tests::test_beads_source_revision("eligibility:pure")
        }),
        true,
    )
    .await;
    assert_eq!(evidence_status, StatusCode::CREATED, "{evidence}");

    let mut eligible_tx = pool.begin().await.unwrap();
    evaluate_claim_eligibility_tx(
        &mut eligible_tx,
        ClaimEligibilityRequest {
            company_id,
            task_id,
            bead_id: "hsm-eligibility-pure",
            actor: "eligibility-worker",
            principal_token_id,
            principal_id: agent_id,
            selection_decision_id: None,
        },
    )
    .await
    .unwrap();
    eligible_tx.commit().await.unwrap();

    let unlinked_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Unlinked','open',2,'eligibility-worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut denied_tx = pool.begin().await.unwrap();
    let denied = evaluate_claim_eligibility_tx(
        &mut denied_tx,
        ClaimEligibilityRequest {
            company_id,
            task_id: unlinked_task,
            bead_id: "hsm-eligibility-unlinked",
            actor: "eligibility-worker",
            principal_token_id,
            principal_id: agent_id,
            selection_decision_id: None,
        },
    )
    .await;
    assert!(matches!(
        denied,
        Err(ClaimPreparationError::Conflict {
            reason: Some(reason),
            ..
        }) if reason == "bead_task_not_linked"
    ));
    denied_tx.commit().await.unwrap();

    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
             (SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_flywheel_claim_refused')"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
}

async fn ready_claim_fence_fixture(
    pool: &PgPool,
    slug: &str,
    bead_id: &str,
    token: &str,
    token_expires_at: Option<DateTime<Utc>>,
) -> (ConsoleState, Uuid, Uuid, Uuid, Uuid) {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Claim Fence') RETURNING id",
    )
    .bind(slug)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,100)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'claim-fence-worker','active',10000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let principal_token_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,expires_at,created_by,principal_kind,principal_id
           ) VALUES($1,'claim-fence-worker',$2,$3,'test','company_agent',$4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .bind(token_expires_at)
    .bind(agent_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Ready','open',1,'claim-fence-worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    link_bead_to_task(pool, company_id, bead_id, task_id, "test", "owner")
        .await
        .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from(format!("/tmp/{slug}")),
        Some(pool.clone()),
    );
    let now = super::database_now(pool).await;
    let (status, body) = bead_evidence_request(
        state.clone(),
        company_id,
        json!({
            "bead_id":bead_id,"task_id":task_id,
            "canonical_status":"in_progress",
            "captured_at":now,"expires_at":now + chrono::Duration::hours(1),
            "gate_summary":{"all_required_passed":true,"critical":0},
            "capacity_summary":{"agents":1},
            "source_revision":super::super::tests::test_beads_source_revision(&format!("claim-fence:{slug}"))
        }),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (state, company_id, task_id, principal_token_id, agent_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn sequential_different_claim_keys_leave_exactly_one_live_operation(pool: PgPool) {
    let token = "hsmp_sequential_claim_fence";
    let bead_id = "hsm-sequential-claim-fence";
    let (state, company_id, task_id, _, _) =
        ready_claim_fence_fixture(&pool, "sequential-claim-fence", bead_id, token, None).await;

    let (first_status, first) = direct_claim_request(
        state.clone(),
        company_id,
        json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"claim-fence-first"}),
        Some(token),
    )
    .await;
    assert_eq!(first_status, StatusCode::CREATED, "{first}");

    let (different_status, different) = direct_claim_request(
        state.clone(),
        company_id,
        json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"claim-fence-second"}),
        Some(token),
    )
    .await;
    assert_eq!(different_status, StatusCode::CONFLICT, "{different}");
    assert_eq!(different["reason"], "claim_operation_active");

    let (replay_status, replay) = direct_claim_request(
        state,
        company_id,
        json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"claim-fence-first"}),
        Some(token),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["operation"]["id"], first["operation"]["id"]);
    assert_eq!(replay["created"], false);

    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             count(*) FILTER (WHERE status IN ('prepared','executing','applied','reconciliation_required')),
             count(*)
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND task_id=$2 AND bead_id=$3 AND operation='claim'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(bead_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_can_prepare_and_replay_claim_without_raw_outbox_update(pool: PgPool) {
    let token = "hsmp_runtime_role_claim";
    let bead_id = "hsm-runtime-role-claim";
    let (_, company_id, task_id, _, _) =
        ready_claim_fence_fixture(&pool, "runtime-role-claim", bead_id, token, None).await;
    let runtime_pool = sqlx::postgres::PgPoolOptions::new()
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
        .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-runtime-role-claim"),
        Some(runtime_pool.clone()),
    );
    let request =
        json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"runtime-role-claim"});

    let (created_status, created) =
        direct_claim_request(state.clone(), company_id, request.clone(), Some(token)).await;
    assert_eq!(created_status, StatusCode::CREATED, "{created}");
    let (replay_status, replay) =
        direct_claim_request(state, company_id, request, Some(token)).await;
    assert_eq!(replay_status, StatusCode::OK, "{replay}");
    assert_eq!(replay["operation"]["id"], created["operation"]["id"]);
    assert_eq!(replay["created"], false);

    let raw_update = sqlx::query(
        "UPDATE company_bead_outbox_operations SET status='refused' WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&runtime_pool)
    .await
    .unwrap_err()
    .to_string();
    assert!(
        raw_update.contains("permission denied for table company_bead_outbox_operations"),
        "{raw_update}"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_different_claim_keys_leave_exactly_one_live_operation(pool: PgPool) {
    let token = "hsmp_concurrent_claim_fence";
    let bead_id = "hsm-concurrent-claim-fence";
    let (state, company_id, task_id, _, _) =
        ready_claim_fence_fixture(&pool, "concurrent-claim-fence", bead_id, token, None).await;
    let first_body = json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"claim-fence-a"});
    let second_body =
        json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"claim-fence-b"});

    let (first, second) = tokio::join!(
        direct_claim_request(state.clone(), company_id, first_body, Some(token)),
        direct_claim_request(state, company_id, second_body, Some(token)),
    );
    let results = [first, second];
    assert_eq!(
        results
            .iter()
            .filter(|(status, _)| *status == StatusCode::CREATED)
            .count(),
        1,
        "{results:?}"
    );
    let refused = results
        .iter()
        .find(|(status, _)| *status == StatusCode::CONFLICT)
        .expect("one different-key claim must be refused");
    assert_eq!(refused.1["reason"], "claim_operation_active");

    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             count(*) FILTER (WHERE status IN ('prepared','executing','applied','reconciliation_required')),
             count(*)
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND task_id=$2 AND bead_id=$3 AND operation='claim'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(bead_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (1, 1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn token_expiring_after_eligibility_cannot_create_outbox_effect(pool: PgPool) {
    let token = "hsmp_expiring_claim_fence";
    let bead_id = "hsm-expiring-claim-fence";
    let expires_at = super::database_now(&pool).await + chrono::Duration::seconds(3);
    let (state, company_id, task_id, _, _) = ready_claim_fence_fixture(
        &pool,
        "expiring-claim-fence",
        bead_id,
        token,
        Some(expires_at),
    )
    .await;

    // Hold the evidence mutex. The request authenticates and passes its first
    // token check before blocking here, then resumes only after wall-clock
    // expiry so the final effect-bound re-attestation is observable.
    let mut evidence_lock = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(company_id.to_string())
        .bind(bead_id)
        .execute(&mut *evidence_lock)
        .await
        .unwrap();
    let request = tokio::spawn(direct_claim_request(
        state,
        company_id,
        json!({"task_id":task_id,"bead_id":bead_id,"idempotency_key":"expiring-claim"}),
        Some(token),
    ));

    let mut reached_evidence_wait = false;
    for _ in 0..100 {
        reached_evidence_wait = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1 FROM pg_stat_activity
                   WHERE datname=current_database()
                     AND pid<>pg_backend_pid()
                     AND state='active'
                     AND wait_event_type='Lock'
                     AND query LIKE '%pg_advisory_xact_lock(hashtext($1),hashtext($2))%'
               )"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if reached_evidence_wait {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        reached_evidence_wait,
        "claim request never reached the post-auth evidence wait"
    );
    let remaining_millis: i64 = sqlx::query_scalar(
        r#"SELECT GREATEST(
               ceil(extract(epoch FROM ($1::timestamptz-clock_timestamp()))*1000),
               0
           )::bigint"#,
    )
    .bind(expires_at)
    .fetch_one(&pool)
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(
        remaining_millis as u64 + 100,
    ))
    .await;
    evidence_lock.commit().await.unwrap();

    let (status, body) = request.await.unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["error"],
        "claim preparation requires an active company-agent principal token"
    );
    let operation_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(operation_count, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn expired_offer_deadline_cannot_create_outbox_effect(pool: PgPool) {
    use crate::company_os::claim_preparation::{
        prepare_claim_tx, ClaimPreparationError, ClaimPreparationRequest,
    };

    let token = "hsmp_expired_offer_fence";
    let bead_id = "hsm-expired-offer-fence";
    let (_state, company_id, task_id, principal_token_id, agent_id) =
        ready_claim_fence_fixture(&pool, "expired-offer-fence", bead_id, token, None).await;
    let mut tx = pool.begin().await.unwrap();
    let result = prepare_claim_tx(
        &mut tx,
        ClaimPreparationRequest {
            company_id,
            task_id,
            bead_id,
            idempotency_key: "expired-offer",
            actor: "claim-fence-worker",
            principal_token_id,
            principal_id: agent_id,
            principal_token: None,
            selection_decision_id: None,
            not_after: Some(super::database_now(&pool).await - chrono::Duration::seconds(1)),
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(ClaimPreparationError::Conflict {
            reason: Some(reason),
            ..
        }) if reason == "claim_offer_expired"
    ));
    tx.commit().await.unwrap();

    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
             (SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_bead_outbox_prepared')"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn deadline_crossing_at_database_insert_is_refused_without_orphan_receipt(pool: PgPool) {
    use crate::company_os::claim_preparation::{
        prepare_claim_tx, ClaimPreparationError, ClaimPreparationRequest,
    };

    let token = "hsmp_database_deadline_fence";
    let bead_id = "hsm-database-deadline-fence";
    let (_state, company_id, task_id, principal_token_id, agent_id) =
        ready_claim_fence_fixture(&pool, "database-deadline-fence", bead_id, token, None).await;

    // Earlier admission reads do not use governance_events. Holding only its
    // insert lock lets the application-side deadline check pass, then forces
    // the atomic receipt/outbox statement to begin after the deadline.
    let mut receipt_lock = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE governance_events IN SHARE MODE")
        .execute(&mut *receipt_lock)
        .await
        .unwrap();
    let not_after = super::database_now(&pool).await + chrono::Duration::seconds(2);
    let mut claim_tx = pool.begin().await.unwrap();
    let claim = prepare_claim_tx(
        &mut claim_tx,
        ClaimPreparationRequest {
            company_id,
            task_id,
            bead_id,
            idempotency_key: "database-deadline-fence",
            actor: "claim-fence-worker",
            principal_token_id,
            principal_id: agent_id,
            principal_token: None,
            selection_decision_id: None,
            not_after: Some(not_after),
        },
    );
    let (result, ()) = tokio::join!(claim, async {
        let mut reached_receipt_wait = false;
        for _ in 0..100 {
            reached_receipt_wait = sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM pg_stat_activity
                       WHERE datname=current_database()
                         AND pid<>pg_backend_pid()
                         AND state='active'
                         AND wait_event_type='Lock'
                         AND query LIKE '%company_runtime_prepare_outbox%'
                   )"#,
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if reached_receipt_wait {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            reached_receipt_wait,
            "claim preparation never reached the forced receipt-insert wait"
        );
        let remaining_millis: i64 = sqlx::query_scalar(
            r#"SELECT GREATEST(
                   ceil(extract(epoch FROM ($1::timestamptz-clock_timestamp()))*1000),
                   0
               )::bigint"#,
        )
        .bind(not_after)
        .fetch_one(&pool)
        .await
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(
            remaining_millis as u64 + 100,
        ))
        .await;
        receipt_lock.commit().await.unwrap();
    });
    assert!(matches!(
        result,
        Err(ClaimPreparationError::Conflict {
            reason: Some(reason),
            ..
        }) if reason == "claim_offer_expired"
    ));
    claim_tx.commit().await.unwrap();

    let counts: (i64, i64) = sqlx::query_as(
        r#"SELECT
             (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
             (SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='authored_bead_outbox_prepared')"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn successful_offer_effect_uses_wall_clock_creation_time(pool: PgPool) {
    use crate::company_os::claim_preparation::{prepare_claim_tx, ClaimPreparationRequest};

    let token = "hsmp_wall_clock_offer_fence";
    let bead_id = "hsm-wall-clock-offer-fence";
    let (_state, company_id, task_id, principal_token_id, agent_id) =
        ready_claim_fence_fixture(&pool, "wall-clock-offer-fence", bead_id, token, None).await;
    let not_after = super::database_now(&pool).await + chrono::Duration::hours(1);
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_sleep(0.1)")
        .execute(&mut *tx)
        .await
        .unwrap();
    let outcome = prepare_claim_tx(
        &mut tx,
        ClaimPreparationRequest {
            company_id,
            task_id,
            bead_id,
            idempotency_key: "wall-clock-offer",
            actor: "claim-fence-worker",
            principal_token_id,
            principal_id: agent_id,
            principal_token: None,
            selection_decision_id: None,
            not_after: Some(not_after),
        },
    )
    .await
    .unwrap();
    let timestamps_valid: bool = sqlx::query_scalar(
        r#"SELECT created_at > transaction_timestamp() + interval '50 milliseconds'
                  AND created_at <= $2
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND id=$3"#,
    )
    .bind(company_id)
    .bind(not_after)
    .bind(outcome.operation.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(
        timestamps_valid,
        "outbox creation must use wall-clock time within the offer deadline"
    );
    tx.commit().await.unwrap();
}
